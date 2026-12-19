//! Prisma3D projects (`.prisma` altered zips, `.proj`, `.pobject`):
//! meshes, materials, node placement and built-in primitives.
//!
//! The format, worked out from real project files (see the C# port notes):
//! a zip whose first byte is altered; `project.proj` (MessagePack) with
//! the root objects and materials; `content/*.pobject` with objects and
//! meshes; `res/*.png` textures. Prisma3D works like Unity (left-handed,
//! Y up); the scene is right-handed Z-up, so (x, y, z) -> (-x, -z, y) and
//! faces are reversed. Skins become an armature with weights (posed like
//! the project shows them), UVs and textures go on the materials, and the
//! pieces of each root object stay together under one parent.

use super::rigged::{armature_from_joints, weights_by_name, ImportedGroup, ImportedRig, ImportedScene, Joint};
use super::{fbx::find_image_bytes, Imported};
use crate::mesh::Mesh;
use glam::{Mat4, Vec3};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const MAX_MP_DEPTH: usize = 256;
const MAX_ARR: usize = 64_000_000;
const MAX_CORNERS: usize = 64_000_000;
const MAX_ZIP_FILES: usize = 32768;
const MAX_ZIP_TOTAL: usize = 512 * 1024 * 1024;
const MAX_ZIP_ONE: usize = 256 * 1024 * 1024;

/// Unity-like space (Prisma3D) to the Z-up scene: (x, y, z) -> (-x, -z, y).
fn k_mat() -> Mat4 {
    Mat4::from_cols_array(&[-1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0])
}

pub fn read(bytes: &[u8], dir: Option<&Path>, name: &str) -> Result<Vec<Imported>, String> {
    Ok(read_rigged(bytes, dir, name)?.meshes)
}

/// Meshes with materials and textures, plus the skeleton and the groups.
pub fn read_rigged(bytes: &[u8], dir: Option<&Path>, _name: &str) -> Result<ImportedScene, String> {
    if is_altered_zip(bytes) || is_zip(bytes) {
        let files = unzip(bytes)?;
        return build_mem(files);
    }
    if !is_project_file(bytes) {
        return Err("not a Prisma3D project (.prisma, .proj, .pobject)".into());
    }
    build_disk(bytes, dir)
}

fn is_altered_zip(h: &[u8]) -> bool {
    h.len() >= 4 && h[0] != 0x50 && h[1] == 0x4B && h[2] == 0x03 && h[3] == 0x04
}

fn is_zip(h: &[u8]) -> bool {
    h.len() >= 4 && h[0] == 0x50 && h[1] == 0x4B && h[2] == 0x03 && h[3] == 0x04
}

fn is_msg_arr(b: u8) -> bool {
    (0x90..=0x9f).contains(&b) || b == 0xdc || b == 0xdd
}

fn is_project_file(h: &[u8]) -> bool {
    if h.len() < 6 {
        return false;
    }
    // The 4th magic byte changes between Prisma3D versions (0x1b, 0x18…).
    let magic = h[0] == 0x14 && h[1] == 0xD3 && h[2] == 0x82;
    (magic && is_msg_arr(h[4])) || (h[0] == 0x00 && h[1] == 0x20 && is_msg_arr(h[4]))
}

// ---------------------------------------------------------------- MessagePack

/// Complete MessagePack value (bins and maps occur in project files
/// even though the scene builder only walks arrays and scalars).
#[allow(dead_code)]
#[derive(Clone, Debug)]
enum Mp {
    Nil,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Bin(Vec<u8>),
    Arr(Vec<Mp>),
    Map(Vec<(Mp, Mp)>),
}

struct MsgPack<'a> {
    b: &'a [u8],
    i: usize,
    poisoned: bool,
}

impl<'a> MsgPack<'a> {
    fn new(b: &'a [u8], start: usize) -> Self {
        Self { b, i: start.min(b.len()), poisoned: false }
    }

    fn u(&mut self, n: usize) -> u64 {
        if self.i + n > self.b.len() {
            self.i = self.b.len();
            return 0;
        }
        let mut v = 0u64;
        for k in 0..n {
            v = (v << 8) | self.b[self.i + k] as u64;
        }
        self.i += n;
        v
    }

    fn str(&mut self, n: usize) -> String {
        if self.i + n > self.b.len() {
            self.i = self.b.len();
            return String::new();
        }
        let s = String::from_utf8_lossy(&self.b[self.i..self.i + n]).into_owned();
        self.i += n;
        s
    }

    fn bin(&mut self, n: usize) -> Vec<u8> {
        if self.i + n > self.b.len() {
            self.i = self.b.len();
            return Vec::new();
        }
        let s = self.b[self.i..self.i + n].to_vec();
        self.i += n;
        s
    }

    fn read(&mut self) -> Mp {
        self.read_at(0)
    }

    fn read_at(&mut self, depth: usize) -> Mp {
        if self.poisoned || depth > MAX_MP_DEPTH {
            self.poisoned = true;
            return Mp::Nil;
        }
        if self.i >= self.b.len() {
            return Mp::Nil;
        }
        let t = self.b[self.i];
        self.i += 1;
        if t <= 0x7f {
            return Mp::Int(t as i64);
        }
        if t >= 0xe0 {
            return Mp::Int(t as i64 - 256);
        }
        if (0x80..=0x8f).contains(&t) {
            return self.map((t & 15) as usize, depth);
        }
        if (0x90..=0x9f).contains(&t) {
            return self.arr((t & 15) as usize, depth);
        }
        if (0xa0..=0xbf).contains(&t) {
            let n = (t & 31) as usize;
            return Mp::Str(self.str(n));
        }
        match t {
            0xc0 => Mp::Nil,
            0xc2 => Mp::Bool(false),
            0xc3 => Mp::Bool(true),
            0xc4 => {
                let n = self.u(1) as usize;
                Mp::Bin(self.bin(n))
            }
            0xc5 => {
                let n = self.u(2) as usize;
                Mp::Bin(self.bin(n))
            }
            0xc6 => {
                let n = self.u(4) as usize;
                Mp::Bin(self.bin(n))
            }
            0xca => Mp::Float(f32::from_bits(self.u(4) as u32) as f64),
            0xcb => Mp::Float(f64::from_bits(self.u(8))),
            0xcc => Mp::Int(self.u(1) as i64),
            0xcd => Mp::Int(self.u(2) as i64),
            0xce => Mp::Int(self.u(4) as i64),
            0xcf => Mp::Int(self.u(8) as i64),
            0xd0 => Mp::Int(self.u(1) as u8 as i8 as i64),
            0xd1 => Mp::Int(self.u(2) as u16 as i16 as i64),
            0xd2 => Mp::Int(self.u(4) as u32 as i32 as i64),
            0xd3 => Mp::Int(self.u(8) as i64),
            0xd9 => {
                let n = self.u(1) as usize;
                Mp::Str(self.str(n))
            }
            0xda => {
                let n = self.u(2) as usize;
                Mp::Str(self.str(n))
            }
            0xdb => {
                let n = self.u(4) as usize;
                Mp::Str(self.str(n))
            }
            0xdc => {
                let n = self.u(2) as usize;
                self.arr(n, depth)
            }
            0xdd => {
                let n = self.u(4) as usize;
                self.arr(n, depth)
            }
            0xde => {
                let n = self.u(2) as usize;
                self.map(n, depth)
            }
            0xdf => {
                let n = self.u(4) as usize;
                self.map(n, depth)
            }
            0xd4 => {
                self.i = (self.i + 2).min(self.b.len());
                Mp::Nil
            }
            0xd5 => {
                self.i = (self.i + 3).min(self.b.len());
                Mp::Nil
            }
            0xd6 => {
                self.i = (self.i + 5).min(self.b.len());
                Mp::Nil
            }
            0xd7 => {
                self.i = (self.i + 9).min(self.b.len());
                Mp::Nil
            }
            0xd8 => {
                self.i = (self.i + 17).min(self.b.len());
                Mp::Nil
            }
            0xc7 => {
                let n = self.u(1) as usize;
                self.i = (self.i + 1 + n).min(self.b.len());
                Mp::Nil
            }
            0xc8 => {
                let n = self.u(2) as usize;
                self.i = (self.i + 1 + n).min(self.b.len());
                Mp::Nil
            }
            0xc9 => {
                let n = self.u(4) as usize;
                self.i = (self.i + 1 + n).min(self.b.len());
                Mp::Nil
            }
            _ => {
                self.i = self.b.len();
                Mp::Nil
            }
        }
    }

    fn arr(&mut self, n: usize, depth: usize) -> Mp {
        if n > MAX_ARR || n > self.b.len().saturating_sub(self.i) {
            self.i = self.b.len();
            return Mp::Arr(Vec::new());
        }
        let mut a = Vec::with_capacity(n.min(1024));
        for _ in 0..n {
            a.push(self.read_at(depth + 1));
            if self.poisoned {
                break;
            }
        }
        Mp::Arr(a)
    }

    fn map(&mut self, n: usize, depth: usize) -> Mp {
        if n > MAX_ARR || n * 2 > self.b.len().saturating_sub(self.i) {
            self.i = self.b.len();
            return Mp::Map(Vec::new());
        }
        let mut d = Vec::with_capacity(n.min(1024));
        for _ in 0..n {
            let k = self.read_at(depth + 1);
            let v = self.read_at(depth + 1);
            if self.poisoned {
                break;
            }
            d.push((k, v));
        }
        Mp::Map(d)
    }
}

fn decode(data: &[u8]) -> Option<Mp> {
    if data.len() <= 4 {
        return None;
    }
    // MessagePack-CSharp LZ4 (newer Prisma3D files): unpacked first.
    for start in [0, 4] {
        if let Some(plain) = lz4_unpack(data, start) {
            if let Mp::Arr(z) = MsgPack::new(&plain, 0).read() {
                if !z.is_empty() {
                    return Some(Mp::Arr(z));
                }
            }
        }
    }
    if let Mp::Arr(v) = MsgPack::new(data, 4).read() {
        if !v.is_empty() {
            return Some(Mp::Arr(v));
        }
    }
    if let Mp::Arr(w) = MsgPack::new(data, 0).read() {
        if !w.is_empty() {
            return Some(Mp::Arr(w));
        }
    }
    None
}

// ---------------------------------------------------------------- LZ4 (MessagePack-CSharp)

/// LZ4 as MessagePack-CSharp writes it: one block (ext 99) or a block
/// array (ext 98 + bins); `None` when the data is not compressed.
fn lz4_unpack(d: &[u8], at: usize) -> Option<Vec<u8>> {
    if at >= d.len() {
        return None;
    }
    let mut i = at;
    if let Some((99, len)) = read_ext(d, &mut i) {
        let end = i + len;
        if end > d.len() {
            return None;
        }
        let mut j = i;
        let size = read_mp_int(d, &mut j)? as usize;
        if size == 0 || size > 512 * 1024 * 1024 || j > end {
            return None;
        }
        let mut out = vec![0u8; size];
        lz4_block(d, j, end - j, &mut out)?;
        return Some(out);
    }
    i = at;
    let t = *d.get(i)?;
    let (count, hdr) = if (0x90..=0x9f).contains(&t) {
        ((t & 15) as usize, 1)
    } else if t == 0xdc {
        ((*d.get(i + 1)? as usize) << 8 | *d.get(i + 2)? as usize, 3)
    } else {
        return None;
    };
    i += hdr;
    if count < 2 {
        return None;
    }
    let (ty, len) = read_ext(d, &mut i)?;
    if ty != 98 {
        return None;
    }
    let lend = i + len;
    if lend > d.len() {
        return None;
    }
    let mut sizes = Vec::new();
    while i < lend {
        sizes.push(read_mp_int(d, &mut i)?);
    }
    if sizes.len() != count - 1 || sizes.iter().any(|&s| s < 0) {
        return None;
    }
    let total: i64 = sizes.iter().sum();
    if total <= 0 || total > 512 * 1024 * 1024 {
        return None;
    }
    let mut all = vec![0u8; total as usize];
    let mut o = 0;
    for s in sizes {
        let bl = read_bin_len(d, &mut i)?;
        if i + bl > d.len() || o + s as usize > all.len() {
            return None;
        }
        lz4_block(d, i, bl, &mut all[o..o + s as usize])?;
        i += bl;
        o += s as usize;
    }
    Some(all)
}

fn read_ext(d: &[u8], i: &mut usize) -> Option<(i32, usize)> {
    let t = *d.get(*i)?;
    let g = |o: usize| d.get(*i + o).copied();
    let (len, ty, adv) = match t {
        0xc7 => (g(1)? as usize, g(2)? as i8 as i32, 3),
        0xc8 => (((g(1)? as usize) << 8) | g(2)? as usize, g(3)? as i8 as i32, 4),
        0xc9 => {
            let l = ((g(1)? as usize) << 24) | ((g(2)? as usize) << 16) | ((g(3)? as usize) << 8) | g(4)? as usize;
            (l, g(5)? as i8 as i32, 6)
        }
        0xd4..=0xd8 => ((1usize) << (t - 0xd4), g(1)? as i8 as i32, 2),
        _ => return None,
    };
    *i += adv;
    if *i + len > d.len() {
        return None;
    }
    Some((ty, len))
}

fn read_mp_int(d: &[u8], i: &mut usize) -> Option<i64> {
    let t = *d.get(*i)?;
    *i += 1;
    if t <= 0x7f {
        return Some(t as i64);
    }
    if t >= 0xe0 {
        return Some(t as i64 - 256);
    }
    let n = match t {
        0xcc | 0xd0 => 1,
        0xcd | 0xd1 => 2,
        0xce | 0xd2 => 4,
        0xcf | 0xd3 => 8,
        _ => return None,
    };
    if *i + n > d.len() {
        return None;
    }
    let mut v = 0u64;
    for k in 0..n {
        v = (v << 8) | d[*i + k] as u64;
    }
    *i += n;
    Some(match t {
        0xd0 => v as u8 as i8 as i64,
        0xd1 => v as u16 as i16 as i64,
        0xd2 => v as u32 as i32 as i64,
        _ => v as i64,
    })
}

fn read_bin_len(d: &[u8], i: &mut usize) -> Option<usize> {
    let t = *d.get(*i)?;
    let g = |o: usize| d.get(*i + o).copied().map(|v| v as usize);
    match t {
        0xc4 => {
            let n = g(1)?;
            *i += 2;
            Some(n)
        }
        0xc5 => {
            let n = (g(1)? << 8) | g(2)?;
            *i += 3;
            Some(n)
        }
        0xc6 => {
            let n = (g(1)? << 24) | (g(2)? << 16) | (g(3)? << 8) | g(4)?;
            *i += 5;
            Some(n)
        }
        _ => None,
    }
}

/// Plain LZ4 block decoder.
fn lz4_block(src: &[u8], si: usize, slen: usize, dst: &mut [u8]) -> Option<()> {
    let send = si + slen;
    let (mut si, mut di) = (si, 0);
    if send > src.len() {
        return None;
    }
    while si < send {
        let token = src[si];
        si += 1;
        let mut lit = (token >> 4) as usize;
        if lit == 15 {
            loop {
                let b = *src.get(si)? as usize;
                si += 1;
                lit += b;
                if b != 255 {
                    break;
                }
            }
        }
        if di + lit > dst.len() || si + lit > send {
            return None;
        }
        dst[di..di + lit].copy_from_slice(&src[si..si + lit]);
        si += lit;
        di += lit;
        if si >= send || di >= dst.len() {
            break;
        }
        let off = *src.get(si)? as usize | ((*src.get(si + 1)? as usize) << 8);
        si += 2;
        if off == 0 || off > di {
            return None;
        }
        let mut ml = (token & 15) as usize;
        if ml == 15 {
            loop {
                let b = *src.get(si)? as usize;
                si += 1;
                ml += b;
                if b != 255 {
                    break;
                }
            }
        }
        ml += 4;
        if di + ml > dst.len() {
            return None;
        }
        if off >= ml {
            dst.copy_within(di - off..di - off + ml, di);
            di += ml;
        } else {
            for _ in 0..ml {
                let v = dst[di - off];
                dst[di] = v;
                di += 1;
            }
        }
    }
    if di != dst.len() {
        return None;
    }
    Some(())
}

// ---------------------------------------------------------------- value helpers

fn mp_arr(v: &Mp) -> Option<&Vec<Mp>> {
    match v {
        Mp::Arr(a) => Some(a),
        _ => None,
    }
}

fn mp_str(v: &Mp) -> Option<&str> {
    match v {
        Mp::Str(s) => Some(s),
        _ => None,
    }
}

fn mp_num(v: &Mp, def: f64) -> f64 {
    match v {
        Mp::Float(f) => *f,
        Mp::Int(i) => *i as f64,
        Mp::Bool(b) => *b as i32 as f64,
        Mp::Str(s) => s.parse().unwrap_or(def),
        _ => def,
    }
}

fn mp_int(v: &Mp, def: i64) -> i64 {
    mp_num(v, def as f64) as i64
}

/// Stable id text for numbers and strings alike.
fn sid(v: &Mp) -> String {
    match v {
        Mp::Int(i) => i.to_string(),
        Mp::Float(f) if (f - f.round()).abs() < 1e-9 => (f.round() as i64).to_string(),
        Mp::Float(f) => format!("{f:?}"),
        Mp::Str(s) => s.clone(),
        Mp::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}

fn json_val(raw: &Mp) -> Value {
    match raw {
        Mp::Str(s) => serde_json::from_str(s).unwrap_or(Value::Null),
        _ => Value::Null,
    }
}

fn json_obj(raw: &Mp) -> serde_json::Map<String, Value> {
    json_val(raw).as_object().cloned().unwrap_or_default()
}

fn jnum(v: Option<&Value>, def: f64) -> f64 {
    match v {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(def),
        Some(Value::String(s)) => s.parse().unwrap_or(def),
        Some(Value::Bool(b)) => *b as i32 as f64,
        _ => def,
    }
}

fn jvec3(raw: &Mp, dx: f64, dy: f64, dz: f64) -> [f64; 3] {
    let d = json_obj(raw);
    [jnum(d.get("x"), dx), jnum(d.get("y"), dy), jnum(d.get("z"), dz)]
}

// ---------------------------------------------------------------- zip (stored + deflated)

/// Unpack a zip (or repaired altered zip) into (name, bytes), in memory.
fn unzip(data: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    let b = data;
    // End of central directory (last 64 KiB + 22).
    if b.len() < 22 {
        return Err("the .prisma zip is corrupt".into());
    }
    let scan = b.len().saturating_sub(65536 + 22);
    let mut eocd = None;
    for o in (scan..=b.len() - 22).rev() {
        if &b[o..o + 4] == b"PK\x05\x06" {
            eocd = Some(o);
            break;
        }
    }
    let Some(eocd) = eocd else { return Err("the .prisma zip is corrupt".into()) };
    let u16_at = |o: usize| u16::from_le_bytes([b[o], b[o + 1]]) as usize;
    let u32_at = |o: usize| u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
    let count = u16_at(eocd + 10);
    let cd_off = u32_at(eocd + 16) as usize;
    if count == 0xFFFF || cd_off == 0xFFFF_FFFF {
        return Err("the .prisma uses zip64, which ATLAS cannot read".into());
    }
    if count > MAX_ZIP_FILES {
        return Err("the .prisma has too many files".into());
    }
    let mut out = Vec::with_capacity(count);
    let mut total = 0usize;
    let mut p = cd_off;
    for _ in 0..count {
        if p + 46 > b.len() || &b[p..p + 4] != b"PK\x01\x02" {
            return Err("the .prisma zip is corrupt".into());
        }
        let method = u16_at(p + 10);
        let comp = u32_at(p + 20) as usize;
        let uncomp = u32_at(p + 24) as usize;
        let (nl, el, cl) = (u16_at(p + 28), u16_at(p + 30), u16_at(p + 32));
        let local = u32_at(p + 42) as usize;
        p += 46;
        if p + nl + el + cl > b.len() {
            return Err("the .prisma zip is corrupt".into());
        }
        let name = String::from_utf8_lossy(&b[p..p + nl]).replace('\\', "/");
        p += nl + el + cl;
        // Altered .prisma zips mutate byte 0 (normally 'P' of the first local header).
        let local_sig_ok = local + 30 <= b.len() && (&b[local..local + 4] == b"PK\x03\x04" || (local == 0 && &b[1..4] == b"K\x03\x04"));
        if !local_sig_ok {
            return Err("the .prisma zip is corrupt".into());
        }
        let data_at = local + 30 + u16_at(local + 26) + u16_at(local + 28);
        if data_at + comp > b.len() || uncomp > MAX_ZIP_ONE {
            return Err("the .prisma zip is corrupt".into());
        }
        if name.contains("..") || name.starts_with('/') || name.ends_with('/') {
            continue;
        }
        total += uncomp;
        if total > MAX_ZIP_TOTAL {
            return Err("the .prisma is too large to unpack".into());
        }
        let bytes = match method {
            0 => {
                if comp != uncomp {
                    return Err("the .prisma zip is corrupt".into());
                }
                b[data_at..data_at + comp].to_vec()
            }
            8 => miniz_oxide::inflate::decompress_to_vec_with_limit(&b[data_at..data_at + comp], MAX_ZIP_ONE)
                .map_err(|_| "the .prisma zip is corrupt".to_string())?,
            _ => continue, // unknown method: skip the entry
        };
        if bytes.len() != uncomp {
            return Err("the .prisma zip is corrupt".into());
        }
        out.push((name, bytes));
    }
    Ok(out)
}

// ---------------------------------------------------------------- scene types

struct PrismaScene {
    meshes: Vec<PrismaMesh>,
    mats: Vec<PrismaMat>,
    textures: Vec<PrismaTex>,
    /// Bones of every root object (keys are `root id/object id`).
    bones: Vec<PrismaBone>,
    /// Root objects: name, first mesh index, mesh count.
    roots: Vec<(String, usize, usize)>,
}

struct PrismaBone {
    key: String,
    name: String,
    parent: Option<String>,
    /// Scene-space placement as the project shows it.
    global: Mat4,
    /// Index into `roots`.
    root: usize,
}

struct PrismaMesh {
    name: String,
    matrix: Mat4,
    subs: Vec<SubMesh>,
    /// Bone keys, in the order the per-vertex joint indices use.
    skin_bones: Vec<String>,
    /// Scene-space inverse bind matrices, parallel to `skin_bones`.
    skin_ibms: Vec<Mat4>,
    /// `bone global * inverse bind`: mesh-local vertex to scene space.
    skin_mats: Vec<Mat4>,
}

struct SubMesh {
    mat: Option<usize>,
    verts: Vec<Vec3>,
    faces: Vec<Vec<u32>>,
    /// Per face-corner UVs, flattened in face order.
    uv: Vec<[f32; 2]>,
    /// Per-vertex joints (into `skin_bones`) and weights.
    joints: Vec<[u16; 4]>,
    weights: Vec<[f32; 4]>,
}

struct PrismaTex {
    name: String,
    data: Vec<u8>,
    /// Pixel-art filtering: ATLAS materials have no such option yet.
    #[allow(dead_code)]
    nearest: bool,
}

struct PrismaMat {
    name: String,
    color: [f32; 4],
    roughness: f32,
    texture: Option<usize>,
    /// Not used yet: ATLAS materials have no alpha-mask / double-sided
    /// switches (the texture alpha still shows).
    #[allow(dead_code)]
    alpha_mask: bool,
    #[allow(dead_code)]
    double_sided: bool,
}

// ---------------------------------------------------------------- file access

/// Project files: unpacked in memory (`.prisma`) or on disk.
enum PrismaFiles {
    Mem(Vec<(String, Vec<u8>)>),
    Disk { root: PathBuf },
}

impl PrismaFiles {
    fn find_pobject(&self, sub: &str, file: &str) -> Option<std::borrow::Cow<'_, [u8]>> {
        use std::borrow::Cow;
        match self {
            PrismaFiles::Mem(files) => {
                let want = format!("{sub}/{file}");
                if let Some((_, d)) = files.iter().find(|(n, _)| n.eq_ignore_ascii_case(&want)) {
                    return Some(Cow::Borrowed(d));
                }
                if let Some((_, d)) = files.iter().find(|(n, _)| n.eq_ignore_ascii_case(file)) {
                    return Some(Cow::Borrowed(d));
                }
                files
                    .iter()
                    .find(|(n, _)| n.rsplit('/').next().unwrap_or("").eq_ignore_ascii_case(file))
                    .map(|(_, d)| Cow::Borrowed(d.as_slice()))
            }
            PrismaFiles::Disk { root } => {
                for c in [root.join(sub).join(file), root.join(file)] {
                    if let Ok(b) = std::fs::read(&c) {
                        return Some(Cow::Owned(b));
                    }
                }
                super::files_below(root, 32768).iter().find_map(|f| {
                    if f.file_name().and_then(|s| s.to_str()).is_some_and(|n| n.eq_ignore_ascii_case(file)) {
                        std::fs::read(f).ok().map(Cow::Owned)
                    } else {
                        None
                    }
                })
            }
        }
    }

    /// Every content file, decoded (renamed or copied `.pobject`s are
    /// found by the id written inside them).
    fn content_index(&self) -> Vec<(String, Mp)> {
        let mut out = Vec::new();
        match self {
            PrismaFiles::Mem(files) => {
                for (n, d) in files {
                    if d.len() > 300 * 1024 * 1024 {
                        continue;
                    }
                    let is_pobj = (n.len() >= 8 && n.as_bytes()[n.len() - 8..].eq_ignore_ascii_case(b".pobject")) || !n.contains('.');
                    if !is_pobj {
                        continue;
                    }
                    if let Some(c) = decode(d) {
                        if is_content(&c) {
                            if let Mp::Arr(a) = &c {
                                out.push((sid(&a[0]), c));
                            }
                        }
                    }
                    if out.len() > 32768 {
                        break;
                    }
                }
            }
            PrismaFiles::Disk { root } => {
                for f in super::files_below(root, 32768) {
                    let ext = f.extension().and_then(|e| e.to_str()).unwrap_or("");
                    if !ext.eq_ignore_ascii_case("pobject") && !ext.is_empty() {
                        continue;
                    }
                    let Ok(d) = std::fs::read(&f) else { continue };
                    if d.len() > 300 * 1024 * 1024 {
                        continue;
                    }
                    if let Some(c) = decode(&d) {
                        if is_content(&c) {
                            if let Mp::Arr(a) = &c {
                                out.push((sid(&a[0]), c));
                            }
                        }
                    }
                }
            }
        }
        out
    }

    fn find_texture(&self, tex: &str) -> Option<(Vec<u8>, String)> {
        let tex = tex.replace('\\', "/");
        let tex = tex.strip_prefix("./").unwrap_or(&tex);
        let base = tex.rsplit('/').next().unwrap_or("");
        match self {
            PrismaFiles::Mem(files) => {
                let res_base = format!("res/{base}");
                for want in [tex, res_base.as_str(), base] {
                    if let Some((n, d)) = files
                        .iter()
                        .find(|(n, _)| n.eq_ignore_ascii_case(want) || n.rsplit('/').next().unwrap_or("").eq_ignore_ascii_case(want))
                    {
                        return Some((d.clone(), n.clone()));
                    }
                }
                None
            }
            PrismaFiles::Disk { root } => {
                let rel = format!("res/{base}");
                let full = root.join(tex).to_string_lossy().into_owned();
                find_image_bytes(Some(root), &full, &rel).map(|d| {
                    let n = full.rsplit(['/', '\\']).next().unwrap_or(base).to_string();
                    (d, n)
                })
            }
        }
    }
}

// ---------------------------------------------------------------- objects & transforms

fn arr_get(a: &[Mp], i: usize) -> Option<&Mp> {
    a.get(i)
}

/// Component properties as name -> raw JSON value.
fn props<'m>(obj: &'m [Mp], comp: &str) -> Option<HashMap<String, &'m Mp>> {
    let comps = mp_arr(arr_get(obj, 2)?)?;
    for c0 in comps {
        let c = mp_arr(c0)?;
        if c.len() < 2 || mp_str(&c[0]) != Some(comp) {
            continue;
        }
        let mut d = HashMap::new();
        if let Some(ps) = c.get(1).and_then(mp_arr) {
            for p0 in ps {
                if let Some(p) = mp_arr(p0) {
                    if p.len() >= 2 {
                        if let Some(k) = mp_str(&p[0]) {
                            d.insert(k.to_string(), &p[1]);
                        }
                    }
                }
            }
        }
        return Some(d);
    }
    None
}

fn primitive_kind(obj: &[Mp]) -> Option<String> {
    let comps = mp_arr(arr_get(obj, 2)?)?;
    for c0 in comps {
        if let Some(c) = mp_arr(c0) {
            if let Some(s) = c.first().and_then(mp_str) {
                if let Some(k) = s.strip_prefix("Primitives.") {
                    return Some(k.to_string());
                }
            }
        }
    }
    None
}

fn q_axis(x: f64, y: f64, z: f64, deg: f64) -> [f64; 4] {
    let h = deg * std::f64::consts::PI / 360.0;
    [x * h.sin(), y * h.sin(), z * h.sin(), h.cos()]
}

fn q_mul(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

/// Unity local transform (left-handed) -> scene matrix.
fn local_matrix(obj: &[Mp]) -> Mat4 {
    let k = k_mat();
    let ki = k.inverse();
    let Some(t) = props(obj, "PTransform") else { return Mat4::IDENTITY };
    let pos = jvec3(t.get("localPosition").copied().unwrap_or(&Mp::Nil), 0.0, 0.0, 0.0);
    let e = jvec3(t.get("localEulerAnglesHint").copied().unwrap_or(&Mp::Nil), 0.0, 0.0, 0.0);
    let s = jvec3(t.get("localScale").copied().unwrap_or(&Mp::Nil), 1.0, 1.0, 1.0);
    // Unity: Z, then X, then Y -> q = qY * qX * qZ.
    let q = q_mul(q_mul(q_axis(0.0, 1.0, 0.0, e[1]), q_axis(1.0, 0.0, 0.0, e[0])), q_axis(0.0, 0.0, 1.0, e[2]));
    let m = Mat4::from_scale_rotation_translation(
        Vec3::new(s[0] as f32, s[1] as f32, s[2] as f32),
        glam::Quat::from_xyzw(q[0] as f32, q[1] as f32, q[2] as f32, q[3] as f32).normalize(),
        Vec3::new(pos[0] as f32, pos[1] as f32, pos[2] as f32),
    );
    k * m * ki
}

// ---------------------------------------------------------------- materials

fn lin(c: f64) -> f32 {
    let v = c as f32;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

#[allow(clippy::too_many_arguments)]
fn build_material(
    md: &[Mp],
    files: &PrismaFiles,
    mats: &mut Vec<PrismaMat>,
    textures: &mut Vec<PrismaTex>,
    tex_cache: &mut HashMap<String, Option<usize>>,
) -> usize {
    let name = md.get(1).and_then(mp_str).unwrap_or("material").to_string();
    let mut color = [0.8f32, 0.8, 0.8, 1.0];
    let (mut roughness, mut alpha_mask, mut double_sided) = (0.6f32, false, false);
    let mut props_map: HashMap<String, &Mp> = HashMap::new();
    if let Some(ps) = md.get(2).and_then(mp_arr) {
        for p0 in ps {
            if let Some(p) = mp_arr(p0) {
                if p.len() >= 2 {
                    if let Some(k) = mp_str(&p[0]) {
                        props_map.insert(k.to_string(), &p[1]);
                    }
                }
            }
        }
    }
    let mut a = 1.0;
    if let Some(raw) = props_map.get("color") {
        let c = json_obj(raw);
        color = [lin(jnum(c.get("r"), 1.0)), lin(jnum(c.get("g"), 1.0)), lin(jnum(c.get("b"), 1.0)), 1.0];
        a = jnum(c.get("a"), 1.0);
    }
    if let Some(raw) = props_map.get("alpha") {
        a *= mp_num(raw, 1.0);
    }
    color[3] = a.clamp(0.0, 1.0) as f32;
    if let Some(raw) = props_map.get("glossiness") {
        roughness = (1.0 - mp_num(raw, 0.4)).clamp(0.0, 1.0) as f32;
    }
    if props_map.get("cullMode").and_then(|v| mp_str(v)).is_some_and(|v| v == "Off" || v == "Front") {
        double_sided = true;
    }
    let mut texture = None;
    if let Some(t) = props_map.get("texture").and_then(|v| mp_str(v)) {
        if !t.is_empty() {
            let key = t.replace('\\', "/").trim_start_matches("./").to_string();
            if !tex_cache.contains_key(&key) {
                let nearest = props_map.get("pixelBlending").and_then(|v| mp_str(v)) == Some("False");
                let ti = files.find_texture(&key).map(|(data, name)| {
                    textures.push(PrismaTex { name, data, nearest });
                    textures.len() - 1
                });
                tex_cache.insert(key.clone(), ti);
            }
            if let Some(&Some(ti)) = tex_cache.get(&key) {
                // PNG with an alpha channel: cut-out (hair, eyelashes…).
                let d = &textures[ti].data;
                if d.len() > 25 && d[0] == 0x89 && (d[25] == 6 || d[25] == 4) {
                    alpha_mask = true;
                }
                texture = Some(ti);
            }
        }
    }
    mats.push(PrismaMat { name, color, roughness, texture, alpha_mask, double_sided });
    mats.len() - 1
}

// ---------------------------------------------------------------- meshes

/// Mesh data layout check (ids, faces, corners, vertices, skin).
fn mesh_ok(md: &[Mp]) -> bool {
    if md.len() < 10 {
        return false;
    }
    for k in [1, 2, 3, 4, 8] {
        if mp_arr(&md[k]).is_none() {
            return false;
        }
    }
    let face_n = mp_arr(&md[2]).unwrap();
    let corners: i64 = face_n.iter().map(|n| mp_int(n, 0)).sum();
    if corners < 0 || corners as usize > MAX_CORNERS {
        return false;
    }
    if mp_arr(&md[4]).unwrap().len() < corners as usize || mp_arr(&md[3]).unwrap().len() < face_n.len() {
        return false;
    }
    let nv = mp_arr(&md[8]).unwrap().len();
    for v in mp_arr(&md[4]).unwrap() {
        let x = mp_int(v, -1);
        if x < 0 || x as usize >= nv {
            return false;
        }
    }
    for p in mp_arr(&md[8]).unwrap() {
        match mp_arr(p) {
            Some(pl) if pl.len() >= 3 => {}
            _ => return false,
        }
    }
    true
}

/// One submesh per material; corners unwelded here, welded per part.
fn build_mesh(md: &[Mp], mats: &[Option<usize>], skinned: bool) -> Option<PrismaMesh> {
    let face_sub = mp_arr(&md[1])?;
    let face_n = mp_arr(&md[2])?;
    let corner_v = mp_arr(&md[4])?;
    let corner_uv: &[Mp] = md.get(5).and_then(mp_arr).map(Vec::as_slice).unwrap_or(&[]);
    let verts = mp_arr(&md[8])?;
    let skin: &[Mp] = md.get(9).and_then(mp_arr).map(Vec::as_slice).unwrap_or(&[]);
    let nf = face_n.len();
    let mut starts = vec![0usize; nf];
    let mut c = 0usize;
    for (f, n) in face_n.iter().enumerate() {
        starts[f] = c;
        c += mp_int(n, 0).max(0) as usize;
    }
    let has_uv = !corner_uv.is_empty();
    // Group faces by resolved material.
    let mut order: Vec<usize> = Vec::new();
    let mut by_sub: HashMap<usize, Vec<usize>> = HashMap::new();
    for f in 0..nf {
        let sub = if f < face_sub.len() { mp_int(&face_sub[f], 0).max(0) as usize } else { 0 };
        by_sub.entry(sub).or_insert_with(|| {
            order.push(sub);
            Vec::new()
        }).push(f);
    }
    let mut subs = Vec::with_capacity(order.len());
    let mut remap = vec![u32::MAX; verts.len()];
    let mut touched: Vec<usize> = Vec::new();
    for sub in order {
        let mat = mats.get(sub).copied().flatten().or_else(|| mats.first().copied().flatten());
        let sub_faces = &by_sub[&sub];
        let mut sm = SubMesh {
            mat,
            verts: Vec::with_capacity(verts.len().min(sub_faces.len() * 4)),
            faces: Vec::with_capacity(sub_faces.len()),
            uv: if has_uv { Vec::with_capacity(sub_faces.len() * 4) } else { Vec::new() },
            joints: Vec::new(),
            weights: Vec::new(),
        };
        for &f in sub_faces {
            let n = mp_int(&face_n[f], 0).max(0) as usize;
            if n < 3 {
                continue;
            }
            // Mirrored on X: corners reversed so the front faces out.
            let mut face = Vec::with_capacity(n);
            for kk in 0..n {
                let ci = starts[f] + (n - kk) % n;
                let vi = mp_int(&corner_v[ci], 0) as usize;
                let slot = &mut remap[vi];
                let li = if *slot != u32::MAX {
                    *slot
                } else {
                    let p = mp_arr(&verts[vi]).unwrap();
                    let (px, py, pz) = (mp_num(&p[0], 0.0) as f32, mp_num(&p[1], 0.0) as f32, mp_num(&p[2], 0.0) as f32);
                    // k_mat(): (x, y, z) -> (-x, -z, y)
                    let id = sm.verts.len() as u32;
                    sm.verts.push(Vec3::new(-px, -pz, py));
                    if skinned {
                        let (mut wv, mut jv) = ([0f32; 4], [0u16; 4]);
                        let mut sum = 0f32;
                        if let Some(sw) = skin.get(vi).and_then(mp_arr) {
                            if sw.len() >= 8 {
                                for j in 0..4 {
                                    jv[j] = mp_int(&sw[j], 0).max(0) as u16;
                                    wv[j] = mp_num(&sw[4 + j], 0.0).max(0.0) as f32;
                                    sum += wv[j];
                                }
                            }
                        }
                        if sum <= 0.0 {
                            wv[0] = 1.0;
                            sum = 1.0;
                            jv[0] = 0;
                        }
                        let inv_sum = 1.0 / sum;
                        for j in 0..4 {
                            wv[j] *= inv_sum;
                            if wv[j] <= 0.0 {
                                jv[j] = 0;
                            }
                        }
                        sm.joints.push(jv);
                        sm.weights.push(wv);
                    }
                    *slot = id;
                    touched.push(vi);
                    id
                };
                face.push(li);
                if has_uv {
                    let (mut u, mut v) = (0f32, 0f32);
                    if let Some(a) = corner_uv.get(ci).and_then(mp_arr) {
                        if a.len() >= 2 {
                            u = mp_num(&a[0], 0.0) as f32;
                            v = 1.0 - mp_num(&a[1], 0.0) as f32;
                        }
                    }
                    sm.uv.push([u, v]);
                }
            }
            sm.faces.push(face);
        }
        for &vi in &touched {
            remap[vi] = u32::MAX;
        }
        touched.clear();
        if !sm.faces.is_empty() {
            subs.push(sm);
        }
    }
    if subs.is_empty() {
        return None;
    }
    Some(PrismaMesh { name: String::new(), matrix: Mat4::IDENTITY, subs, skin_bones: Vec::new(), skin_ibms: Vec::new(), skin_mats: Vec::new() })
}

// ---------------------------------------------------------------- scene

fn is_content(v: &Mp) -> bool {
    match mp_arr(v) {
        Some(a) => a.len() >= 2 && mp_str(&a[0]).is_some() && mp_arr(&a[1]).is_some(),
        None => false,
    }
}

fn is_project(v: &Mp) -> bool {
    match mp_arr(v) {
        Some(a) => a.len() >= 3 && mp_arr(&a[1]).is_some() && mp_arr(&a[2]).is_some() && mp_str(&a[0]).is_none(),
        None => false,
    }
}

/// Objects written in the project itself, with a mesh list after the
/// materials (single-file projects of other Prisma3D versions).
fn is_embedded(e: &[Mp]) -> bool {
    let (Some(objs), Some(mats)) = (e.get(1).and_then(mp_arr), e.get(3).and_then(mp_arr)) else { return false };
    let Some(first) = objs.first().and_then(mp_arr) else { return false };
    if first.len() < 4 || mp_str(&first[0]).is_some() || mp_arr(&first[2]).is_none() {
        return false;
    }
    match mats.first().and_then(mp_arr) {
        Some(m0) => (m0.len() == 9 || m0.len() == 11) && mp_arr(&m0[1]).is_some(),
        None => false,
    }
}

fn build_mem(files: Vec<(String, Vec<u8>)>) -> Result<ImportedScene, String> {
    let proj_idx = files
        .iter()
        .enumerate()
        .filter(|(_, (n, _))| n.len() >= 5 && n.as_bytes()[n.len() - 5..].eq_ignore_ascii_case(b".proj"))
        .min_by(|(_, a), (_, b)| a.0.cmp(&b.0))
        .map(|(i, _)| i)
        .ok_or_else(|| "the .prisma has no project (.proj)".to_string())?;
    let proj = files[proj_idx].1.clone();
    let scene = build_scene(&proj, &PrismaFiles::Mem(files))?;
    into_scene(scene)
}

fn build_disk(proj_bytes: &[u8], dir: Option<&Path>) -> Result<ImportedScene, String> {
    let root = dir.map(|p| p.to_path_buf()).unwrap_or_else(|| PathBuf::from("."));
    let scene = build_scene(proj_bytes, &PrismaFiles::Disk { root })?;
    into_scene(scene)
}

fn build_scene(proj_bytes: &[u8], files: &PrismaFiles) -> Result<PrismaScene, String> {
    let mut proj = decode(proj_bytes).ok_or_else(|| "the Prisma3D project is corrupt".to_string())?;
    let mut lone_content: Option<Mp> = None;
    // Single-file projects: [settings, objects, materials, meshes] all in
    // the .proj, meshes without the edge lists.
    if let Mp::Arr(e) = &proj {
        if e.len() >= 4 && mp_arr(&e[1]).is_some() && e.get(3).and_then(mp_arr).is_some_and(|l| !l.is_empty()) && is_embedded(e) {
            let mut meshes = Vec::new();
            for md0 in mp_arr(&e[3]).unwrap() {
                let Some(md) = mp_arr(md0) else { continue };
                if md.len() == 9 {
                    meshes.push(Mp::Arr(vec![
                        md[0].clone(),
                        md[1].clone(),
                        md[2].clone(),
                        md[3].clone(),
                        md[4].clone(),
                        md[5].clone(),
                        Mp::Arr(Vec::new()),
                        Mp::Arr(Vec::new()),
                        md[6].clone(),
                        md[7].clone(),
                        md[8].clone(),
                    ]));
                } else {
                    meshes.push(Mp::Arr(md.clone()));
                }
            }
            let (mut root_id, mut root_name) = (None, "Prisma3D".to_string());
            for o0 in mp_arr(&e[1]).unwrap() {
                let Some(o) = mp_arr(o0) else { continue };
                if o.len() < 4 {
                    continue;
                }
                if mp_num(&o[3], -1.0) < 0.0 {
                    root_id = Some(o[0].clone());
                    root_name = mp_str(&o[1]).unwrap_or(&root_name).to_string();
                    break;
                }
            }
            let root_id = root_id.unwrap_or_else(|| mp_arr(&mp_arr(&e[1]).unwrap()[0]).unwrap()[0].clone());
            let cid = sid(&root_id);
            lone_content = Some(Mp::Arr(vec![Mp::Str(cid.clone()), e[1].clone(), Mp::Arr(meshes)]));
            proj = Mp::Arr(vec![e[0].clone(), Mp::Arr(vec![Mp::Arr(vec![Mp::Str(cid), Mp::Str(root_name), Mp::Arr(Vec::new())])]), e[2].clone()]);
        }
    }
    if is_content(&proj) {
        // A content file on its own: one root object, no materials.
        if let Mp::Arr(pl) = &proj {
            let mut root_name = "Prisma3D".to_string();
            for o0 in mp_arr(&pl[1]).unwrap() {
                if let Some(o) = mp_arr(o0) {
                    if o.len() > 1 && sid(&o[0]) == sid(&pl[0]) {
                        root_name = mp_str(&o[1]).unwrap_or(&root_name).to_string();
                    }
                }
            }
            let cid = sid(&pl[0]);
            lone_content = Some(proj.clone());
            proj = Mp::Arr(vec![Mp::Arr(Vec::new()), Mp::Arr(vec![Mp::Arr(vec![Mp::Str(cid), Mp::Str(root_name), Mp::Arr(Vec::new())])]), Mp::Arr(Vec::new())]);
        }
    }
    if !is_project(&proj) {
        return Err("the Prisma3D project is corrupt or from an unknown Prisma3D version".into());
    }
    let p = mp_arr(&proj).unwrap();
    let mut scene = PrismaScene { meshes: Vec::new(), mats: Vec::new(), textures: Vec::new(), bones: Vec::new(), roots: Vec::new() };
    let mut tex_cache: HashMap<String, Option<usize>> = HashMap::new();
    let mut materials: HashMap<String, usize> = HashMap::new();
    for md0 in mp_arr(&p[2]).unwrap() {
        if let Some(md) = mp_arr(md0) {
            if md.len() >= 3 {
                materials.insert(sid(&md[0]), build_material(md, files, &mut scene.mats, &mut scene.textures, &mut tex_cache));
            }
        }
    }
    let mut meshes_made = 0;
    let mut missing = Vec::new();
    let mut index: Option<Vec<(String, Mp)>> = None;
    let mut used: Vec<usize> = Vec::new();
    for r0 in mp_arr(&p[1]).unwrap() {
        let Some(root_obj) = mp_arr(r0) else { continue };
        if root_obj.len() < 2 {
            continue;
        }
        let cid = sid(&root_obj[0]);
        let content: Option<Mp> = match &lone_content {
            Some(c) => Some(c.clone()),
            None => {
                let mut c = files.find_pobject("content", &format!("{cid}.pobject")).and_then(|b| decode(&b));
                if !c.as_ref().is_some_and(is_content) {
                    // Not by its file name: by the id written inside each
                    // .pobject (renamed or copied files), then any left over.
                    let idx = index.get_or_insert_with(|| files.content_index());
                    c = idx.iter().find(|(k, _)| *k == cid).map(|(_, v)| v.clone());
                    if !c.as_ref().is_some_and(is_content) {
                        if let Some((pos, _)) = idx.iter().enumerate().find(|(i, _)| !used.contains(i)) {
                            used.push(pos);
                            c = Some(idx[pos].1.clone());
                        }
                    }
                }
                c
            }
        };
        let Some(content) = content else {
            missing.push(mp_str(&root_obj[1]).unwrap_or(&cid).to_string());
            continue;
        };
        if !is_content(&content) {
            missing.push(mp_str(&root_obj[1]).unwrap_or(&cid).to_string());
            continue;
        }
        let c = mp_arr(&content).unwrap();
        let root_index = scene.roots.len();
        let first_mesh = scene.meshes.len();
        let key = |id: &str| format!("{cid}/{id}");
        let mut joint_ids: Vec<String> = Vec::new();
        let mut objs: Vec<&Vec<Mp>> = Vec::new();
        for o0 in mp_arr(&c[1]).unwrap() {
            if let Some(o) = mp_arr(o0) {
                if o.len() >= 3 && mp_arr(&o[2]).is_some() {
                    objs.push(o);
                }
            }
        }
        let mut mesh_data: HashMap<String, &[Mp]> = HashMap::new();
        if let Some(md_list) = c.get(2).and_then(mp_arr) {
            for md0 in md_list {
                if let Some(md) = mp_arr(md0) {
                    if md.len() >= 10 && mesh_ok(md) {
                        mesh_data.insert(sid(&md[0]), md.as_slice());
                    }
                }
            }
        }
        // One node per object, parented like in Prisma3D.
        let mut node_of: HashMap<String, usize> = HashMap::new();
        let mut by_id: HashMap<String, &Vec<Mp>> = HashMap::new();
        let mut locals: Vec<Mat4> = Vec::new();
        for &o in &objs {
            let id = sid(&o[0]);
            if node_of.contains_key(&id) {
                continue;
            }
            by_id.insert(id.clone(), o);
            let src = if id == cid && root_obj.len() >= 3 {
                match mp_arr(&root_obj[2]) {
                    Some(l) if !l.is_empty() => root_obj,
                    _ => o,
                }
            } else {
                o
            };
            locals.push(local_matrix(src));
            node_of.insert(id, locals.len() - 1);
        }
        let mut parents: Vec<Option<usize>> = vec![None; locals.len()];
        for &o in &objs {
            let id = sid(&o[0]);
            let Some(&ni) = node_of.get(&id) else { continue };
            let pid = if o.len() > 3 { sid(&o[3]) } else { String::new() };
            if !pid.is_empty() && pid != id {
                if let Some(&pn) = node_of.get(&pid) {
                    parents[ni] = Some(pn);
                }
            }
        }
        // Global transforms, memoized.
        let mut glob: Vec<Option<Mat4>> = vec![None; locals.len()];
        let mut bone_ids: HashMap<String, ()> = HashMap::new();
        for &o in &objs {
            if props(o, "PBone").is_some() {
                bone_ids.insert(sid(&o[0]), ());
            }
        }
        for &o in &objs {
            let Some(mr) = props(o, "PMeshRenderer") else { continue };
            let id = sid(&o[0]);
            let Some(&ni) = node_of.get(&id) else { continue };
            let mut mats = Vec::new();
            if let Some(raw) = mr.get("materials") {
                let ids = json_obj(raw);
                if let Some(Value::Array(list)) = ids.get("ids") {
                    for mid in list {
                        let key = match mid {
                            Value::String(s) => s.clone(),
                            Value::Number(n) => n.to_string(),
                            _ => continue,
                        };
                        mats.push(materials.get(&key).copied());
                    }
                }
            }
            let mesh_ref = mr.get("pMesh").map(|r| json_obj(r)).and_then(|m| m.get("id").cloned()).map(|v| match &v {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                _ => String::new(),
            }).unwrap_or_default();
            let skinned = mr.get("isSkinned").and_then(|v| mp_str(v)) == Some("True") && !bone_ids.is_empty();
            let mut mesh: Option<PrismaMesh> = None;
            let mut skin_ids: Vec<String> = Vec::new();
            if !mesh_ref.is_empty() {
                if let Some(mdat) = mesh_data.get(&mesh_ref) {
                    if skinned {
                        if let Some(raw) = mr.get("skinBones") {
                            if let Some(Value::Array(list)) = json_obj(raw).get("ids") {
                                for s in list {
                                    match s {
                                        Value::String(x) => skin_ids.push(x.clone()),
                                        Value::Number(n) => skin_ids.push(n.to_string()),
                                        _ => {}
                                    }
                                }
                            }
                        }
                    }
                    mesh = build_mesh(mdat, &mats, skinned && !skin_ids.is_empty());
                    if let Some(m) = mesh.as_mut() {
                        if skinned && !skin_ids.is_empty() {
                            m.skin_bones = skin_ids.iter().map(|sb| if node_of.contains_key(sb) { key(sb) } else { key(&id) }).collect();
                            let binds = mdat.get(10).and_then(mp_arr);
                            let k = k_mat();
                            let ki = k.inverse();
                            for (j, sb) in skin_ids.iter().enumerate() {
                                let bn = node_of.get(sb).copied().unwrap_or(ni);
                                let bm = binds.and_then(|b| b.get(j)).and_then(mp_arr);
                                let ibm = match bm {
                                    Some(bm) if bm.len() >= 16 => {
                                        let cols: Vec<f32> = bm.iter().take(16).map(|v| mp_num(v, 0.0) as f32).collect();
                                        k * Mat4::from_cols_slice(&cols) * ki
                                    }
                                    _ => global(bn, &locals, &parents, &mut glob, 0).inverse() * global(ni, &locals, &parents, &mut glob, 0),
                                };
                                m.skin_ibms.push(ibm);
                                m.skin_mats.push(global(bn, &locals, &parents, &mut glob, 0) * ibm);
                                let jid = if node_of.contains_key(sb) { sb.clone() } else { id.clone() };
                                if !joint_ids.contains(&jid) {
                                    joint_ids.push(jid);
                                }
                            }
                        }
                    }
                }
            }
            if mesh.is_none() {
                if let Some(kind) = primitive_kind(o) {
                    mesh = primitive_mesh(&kind, mats.first().copied().flatten());
                }
            }
            let Some(mut mesh) = mesh else { continue };
            mesh.name = mp_str(&o[1]).unwrap_or("mesh").to_string();
            mesh.matrix = global(ni, &locals, &parents, &mut glob, 0);
            // A rigid piece inside a bone follows it as a one-bone skin.
            if mesh.skin_bones.is_empty() && !bone_ids.is_empty() {
                let mut pp = if o.len() > 3 { sid(&o[3]) } else { String::new() };
                for _ in 0..256 {
                    if pp.is_empty() || !by_id.contains_key(&pp) {
                        break;
                    }
                    if bone_ids.contains_key(&pp) {
                        let bn = node_of[&pp];
                        mesh.skin_bones = vec![key(&pp)];
                        mesh.skin_ibms = vec![global(bn, &locals, &parents, &mut glob, 0).inverse() * mesh.matrix];
                        mesh.skin_mats = vec![mesh.matrix];
                        if !joint_ids.contains(&pp) {
                            joint_ids.push(pp.clone());
                        }
                        // Every corner fully on the one bone.
                        for sm in &mut mesh.subs {
                            sm.joints = vec![[0u16; 4]; sm.verts.len()];
                            sm.weights = vec![[1.0, 0.0, 0.0, 0.0]; sm.verts.len()];
                        }
                        break;
                    }
                    let po = by_id[&pp];
                    pp = if po.len() > 3 { sid(&po[3]) } else { String::new() };
                }
            }
            meshes_made += 1;
            scene.meshes.push(mesh);
        }
        // Every bone of this root (and any node a skin uses as one), parented
        // to its nearest bone ancestor, in file order.
        let is_joint = |i: &str| bone_ids.contains_key(i) || joint_ids.iter().any(|j| j == i);
        if !joint_ids.is_empty() {
            for &o in &objs {
                let id = sid(&o[0]);
                if !is_joint(&id) || scene.bones.iter().any(|b| b.key == key(&id)) {
                    continue;
                }
                let mut parent = None;
                let mut pp = if o.len() > 3 { sid(&o[3]) } else { String::new() };
                for _ in 0..256 {
                    if pp.is_empty() || pp == id || !by_id.contains_key(&pp) {
                        break;
                    }
                    if is_joint(&pp) {
                        parent = Some(key(&pp));
                        break;
                    }
                    let po = by_id[&pp];
                    pp = if po.len() > 3 { sid(&po[3]) } else { String::new() };
                }
                let ni = node_of[&id];
                scene.bones.push(PrismaBone {
                    key: key(&id),
                    name: mp_str(&o[1]).unwrap_or("Bone").to_string(),
                    parent,
                    global: global(ni, &locals, &parents, &mut glob, 0),
                    root: root_index,
                });
            }
        }
        let root_name = mp_str(&root_obj[1]).unwrap_or("Prisma3D").to_string();
        scene.roots.push((root_name, first_mesh, scene.meshes.len() - first_mesh));
    }
    if meshes_made == 0 {
        if !missing.is_empty() {
            return Err(format!(
                "this Prisma3D project is missing its meshes ({} .pobject files in the «content» folder: {})",
                missing.len(),
                missing.join(", ")
            ));
        }
        return Err("the Prisma3D project has no meshes ATLAS can read".into());
    }
    Ok(scene)
}

fn global(ni: usize, locals: &[Mat4], parents: &[Option<usize>], glob: &mut [Option<Mat4>], depth: usize) -> Mat4 {
    if let Some(g) = glob[ni] {
        return g;
    }
    if depth > 1024 {
        return locals[ni];
    }
    let mut g = locals[ni];
    if let Some(p) = parents[ni] {
        if p < locals.len() {
            g = global(p, locals, parents, glob, depth + 1) * g;
        }
    }
    glob[ni] = Some(g);
    g
}

fn prisma_material(mat: &PrismaMat, textures: &[PrismaTex]) -> crate::scene::Material {
    let mut m = crate::scene::Material { base_color: mat.color, roughness: mat.roughness, ..Default::default() };
    if let Some(tex) = mat.texture.and_then(|i| textures.get(i)) {
        let name = if tex.name.is_empty() { "texture.png" } else { tex.name.as_str() };
        let mut slot = crate::texture::TextureSlot::from_path(name.to_string());
        slot.embed_force(&tex.data, crate::texture::mime_for_path(name));
        m.base_tex = slot;
    }
    m
}

/// One vertex's `(bone key, weight)` list.
type SkinRow = Vec<(String, f32)>;

/// Each sub-mesh becomes one object: UVs and material (with its texture),
/// skinned vertices placed in the pose the project shows, and one armature
/// per root object whose bones those skins use.
fn into_scene(scene: PrismaScene) -> Result<ImportedScene, String> {
    let mut meshes = Vec::with_capacity(scene.meshes.len());
    // Per output mesh: (prisma mesh index, per-vertex (bone key, weight)).
    let mut skinned: Vec<(usize, usize, Vec<SkinRow>)> = Vec::new();
    let mut first_out = Vec::with_capacity(scene.meshes.len() + 1);
    for (mi, mesh) in scene.meshes.iter().enumerate() {
        first_out.push(meshes.len());
        let multi = mesh.subs.len() > 1;
        let skin = !mesh.skin_bones.is_empty() && mesh.skin_mats.len() == mesh.skin_bones.len();
        let to_local = mesh.matrix.inverse();
        for sm in &mesh.subs {
            if sm.faces.is_empty() {
                continue;
            }
            let mut m = Mesh { verts: sm.verts.clone(), faces: sm.faces.clone(), smooth: true, ..Mesh::default() };
            let corners: usize = sm.faces.iter().map(Vec::len).sum();
            if sm.uv.len() == corners {
                let mut at = 0;
                m.uvs = sm
                    .faces
                    .iter()
                    .map(|f| {
                        let uv = sm.uv[at..at + f.len()].iter().map(|t| glam::Vec2::new(t[0], t[1])).collect();
                        at += f.len();
                        uv
                    })
                    .collect();
            }
            if skin {
                // Deform to the pose shown in Prisma3D (the bones' current
                // placement): that pose becomes the armature's rest pose.
                let has_w = sm.joints.len() == sm.verts.len() && sm.weights.len() == sm.verts.len();
                let mut rows = Vec::with_capacity(sm.verts.len());
                for (v, p) in m.verts.iter_mut().enumerate() {
                    let (jv, wv) = if has_w { (sm.joints[v], sm.weights[v]) } else { ([0; 4], [1.0, 0.0, 0.0, 0.0]) };
                    let mut world = Vec3::ZERO;
                    let mut sum = 0.0;
                    let mut row = Vec::new();
                    for k in 0..4 {
                        let (j, w) = (jv[k] as usize, wv[k]);
                        if w <= 0.0 || j >= mesh.skin_mats.len() {
                            continue;
                        }
                        world += mesh.skin_mats[j].transform_point3(*p) * w;
                        sum += w;
                        row.push((mesh.skin_bones[j].clone(), w));
                    }
                    let world = if sum > 1e-6 { world / sum } else { mesh.matrix.transform_point3(*p) };
                    *p = to_local.transform_point3(world);
                    rows.push(row);
                }
                skinned.push((mi, meshes.len(), rows));
            }
            let mat = sm.mat.and_then(|i| scene.mats.get(i));
            let name = match mat {
                Some(mat) if multi => format!("{} [{}]", mesh.name, mat.name),
                None if multi => format!("{} [?]", mesh.name),
                _ => mesh.name.clone(),
            };
            meshes.push(Imported {
                name,
                mesh: m,
                matrix: mesh.matrix,
                color: mat.map(|m| m.color),
                material: mat.map(|m| prisma_material(m, &scene.textures)),
            });
        }
    }
    first_out.push(meshes.len());
    if meshes.is_empty() {
        return Err("the Prisma3D project has no meshes ATLAS can read".into());
    }
    let mut rigs = Vec::new();
    let mut groups = Vec::new();
    for (ri, (name, first, count)) in scene.roots.iter().enumerate() {
        let outs: Vec<usize> = (first_out[*first]..first_out[first + count]).collect();
        let bones: Vec<&PrismaBone> = scene.bones.iter().filter(|b| b.root == ri).collect();
        let mut rig = None;
        if !bones.is_empty() && skinned.iter().any(|(mi, ..)| (*first..first + count).contains(mi)) {
            let joints: Vec<Joint> = bones
                .iter()
                .map(|b| Joint {
                    name: b.name.clone(),
                    parent: b.parent.as_ref().and_then(|p| bones.iter().position(|x| &x.key == p)),
                    head: b.global.w_axis.truncate(),
                })
                .collect();
            let armature = armature_from_joints(&joints);
            let index: HashMap<&str, usize> = bones.iter().enumerate().map(|(i, b)| (b.key.as_str(), i)).collect();
            let mut skins = Vec::new();
            for (mi, out, rows) in &skinned {
                if !(*first..first + count).contains(mi) {
                    continue;
                }
                let per_vertex: Vec<Vec<(usize, f32)>> =
                    rows.iter().map(|row| row.iter().filter_map(|(k, w)| index.get(k.as_str()).map(|&i| (i, *w))).collect()).collect();
                skins.push((*out, weights_by_name(&armature, &per_vertex)));
            }
            rig = Some(rigs.len());
            rigs.push(ImportedRig { name: name.clone(), armature, skins });
        }
        if outs.len() > 1 || rig.is_some() {
            groups.push(ImportedGroup { name: name.clone(), meshes: outs, rig });
        }
    }
    Ok(ImportedScene { meshes, rigs, groups })
}

#[cfg(test)]
fn scene_to_imported(scene: &PrismaScene) -> Result<Vec<Imported>, String> {
    let mut out = Vec::new();
    for mesh in &scene.meshes {
        let multi = mesh.subs.len() > 1;
        for sm in &mesh.subs {
            if sm.faces.is_empty() {
                continue;
            }
            let m = Mesh { verts: sm.verts.clone(), faces: sm.faces.clone(), smooth: true, ..Mesh::default() };
            let (name, color) = match sm.mat.and_then(|i| scene.mats.get(i)) {
                Some(mat) if multi => (format!("{} [{}]", mesh.name, mat.name), Some(mat.color)),
                Some(mat) => (mesh.name.clone(), Some(mat.color)),
                None if multi => (format!("{} [?]", mesh.name), None),
                None => (mesh.name.clone(), None),
            };
            out.push(Imported { name, mesh: m, matrix: mesh.matrix, color, material: None });
        }
    }
    if out.is_empty() {
        return Err("the Prisma3D project has no meshes ATLAS can read".into());
    }
    Ok(out)
}

// ---------------------------------------------------------------- built-in primitives

/// Every triangle with its front where its normals point.
fn fix_winding(pos: &[f32], nor: &[f32], tris: &mut [[u32; 3]]) {
    for t in tris.iter_mut() {
        let (a, b, c) = (t[0] as usize * 3, t[1] as usize * 3, t[2] as usize * 3);
        if c + 2 >= pos.len() || c + 2 >= nor.len() {
            continue;
        }
        let (ux, uy, uz) = (pos[b] - pos[a], pos[b + 1] - pos[a + 1], pos[b + 2] - pos[a + 2]);
        let (vx, vy, vz) = (pos[c] - pos[a], pos[c + 1] - pos[a + 1], pos[c + 2] - pos[a + 2]);
        let (fx, fy, fz) = (uy * vz - uz * vy, uz * vx - ux * vz, ux * vy - uy * vx);
        let (wx, wy, wz) = (nor[a] + nor[b] + nor[c], nor[a + 1] + nor[b + 1] + nor[c + 1], nor[a + 2] + nor[b + 2] + nor[c + 2]);
        if fx * wx + fy * wy + fz * wz < 0.0 {
            t.swap(1, 2);
        }
    }
}

struct PrimBuild {
    pos: Vec<f32>,
    nor: Vec<f32>,
    uv: Vec<[f32; 2]>,
    tris: Vec<[u32; 3]>,
}

impl PrimBuild {
    #[allow(clippy::too_many_arguments)]
    fn v(&mut self, px: f32, py: f32, pz: f32, nx: f32, ny: f32, nz: f32, u: f32, w: f32) {
        self.pos.extend([px, py, pz]);
        self.nor.extend([nx, ny, nz]);
        self.uv.push([u, w]);
    }
    fn nv(&self) -> u32 {
        (self.pos.len() / 3) as u32
    }
}

/// Prisma3D's built-in shapes («Primitives.PrimitiveCube»…), unit size.
fn primitive_mesh(kind: &str, mat: Option<usize>) -> Option<PrismaMesh> {
    let k = kind.to_lowercase();
    // Built in Y-up like the C# version, converted on the way out.
    let mut b = PrimBuild { pos: Vec::new(), nor: Vec::new(), uv: Vec::new(), tris: Vec::new() };
    if k.contains("plane") || k.contains("quad") {
        b.v(-0.5, 0.0, -0.5, 0.0, 1.0, 0.0, 0.0, 0.0);
        b.v(0.5, 0.0, -0.5, 0.0, 1.0, 0.0, 1.0, 0.0);
        b.v(0.5, 0.0, 0.5, 0.0, 1.0, 0.0, 1.0, 1.0);
        b.v(-0.5, 0.0, 0.5, 0.0, 1.0, 0.0, 0.0, 1.0);
        b.tris.extend([[0, 1, 2], [0, 2, 3]]);
    } else if k.contains("sphere") || k.contains("capsule") || k.contains("cylinder") || k.contains("cone") || k.contains("torus") {
        let (seg, rings) = (32usize, 16usize);
        let (torus, cone, cyl, caps) = (k.contains("torus"), k.contains("cone"), k.contains("cylinder"), k.contains("capsule"));
        for i in 0..=rings {
            for j in 0..=seg {
                let a = j as f32 / seg as f32 * std::f32::consts::TAU;
                let t = i as f32 / rings as f32;
                let (ca, sa) = (a.cos(), a.sin());
                let (px, py, pz, nx, ny, nz) = if torus {
                    let (bb, r, rr) = (t * std::f32::consts::TAU, 0.75f32, 0.25f32);
                    let (nx, ny, nz) = (ca * bb.cos(), bb.sin(), sa * bb.cos());
                    (ca * r + nx * rr, ny * rr, sa * r + nz * rr, nx, ny, nz)
                } else if cyl || cone {
                    let r = if cone { 0.5 * (1.0 - t) } else { 0.5 };
                    (ca * r, t - 0.5, sa * r, ca, if cone { 0.5 } else { 0.0 }, sa)
                } else {
                    let ph = t * std::f32::consts::PI;
                    let (nx, ny, nz) = (ca * ph.sin(), -ph.cos(), sa * ph.sin());
                    let mut py = ny * 0.5;
                    if caps {
                        py += if ny >= 0.0 { 0.5 } else { -0.5 };
                    }
                    (nx * 0.5, py, nz * 0.5, nx, ny, nz)
                };
                b.v(px, py, pz, nx, ny, nz, j as f32 / seg as f32, t);
            }
        }
        for i in 0..rings {
            for j in 0..seg {
                let (a0, a1) = ((i * (seg + 1) + j) as u32, ((i + 1) * (seg + 1) + j) as u32);
                b.tris.extend([[a0, a1, a0 + 1], [a1, a1 + 1, a0 + 1]]);
            }
        }
        if cyl || cone {
            let ys: &[f32] = if cone { &[-0.5] } else { &[-0.5, 0.5] };
            for &y in ys {
                let c0 = b.nv();
                b.v(0.0, y, 0.0, 0.0, if y > 0.0 { 1.0 } else { -1.0 }, 0.0, 0.5, 0.5);
                for j in 0..=seg {
                    let a = j as f32 / seg as f32 * std::f32::consts::TAU;
                    b.v(a.cos() * 0.5, y, a.sin() * 0.5, 0.0, if y > 0.0 { 1.0 } else { -1.0 }, 0.0, 0.5 + a.cos() * 0.5, 0.5 + a.sin() * 0.5);
                }
                for j in 0..seg as u32 {
                    b.tris.push([c0, c0 + 1 + j, c0 + 2 + j]);
                }
            }
        }
    } else {
        // Box.
        for [nx, ny, nz] in [[0, 1, 0], [0, -1, 0], [1, 0, 0], [-1, 0, 0], [0, 0, 1], [0, 0, -1]] {
            let (nx, ny, nz) = (nx as f32, ny as f32, nz as f32);
            let (ux, uy, uz) = (if ny != 0.0 || nz != 0.0 { 1.0 } else { 0.0 }, 0.0, if nx != 0.0 { 1.0 } else { 0.0 });
            let (vx, vy, vz) = (uy * nz - uz * ny, uz * nx - ux * nz, ux * ny - uy * nx);
            let base = b.nv();
            for c in 0..4 {
                let (su, sv) = (if c == 1 || c == 2 { 0.5 } else { -0.5 }, if c >= 2 { 0.5 } else { -0.5 });
                b.v(
                    nx * 0.5 + ux * su + vx * sv,
                    ny * 0.5 + uy * su + vy * sv,
                    nz * 0.5 + uz * su + vz * sv,
                    nx,
                    ny,
                    nz,
                    su + 0.5,
                    sv + 0.5,
                );
            }
            b.tris.extend([[base, base + 1, base + 2], [base, base + 2, base + 3]]);
        }
    }
    fix_winding(&b.pos, &b.nor, &mut b.tris);
    // To the scene (a rotation: the fixed winding stays correct).
    let c = super::y_up_to_z_up;
    let verts: Vec<Vec3> = b.pos.chunks(3).map(|p| c(Vec3::new(p[0], p[1], p[2]))).collect();
    let faces: Vec<Vec<u32>> = b.tris.iter().map(|t| vec![t[0], t[1], t[2]]).collect();
    let mut sm = SubMesh { mat, verts, faces, uv: Vec::new(), joints: Vec::new(), weights: Vec::new() };
    for t in &b.tris {
        for &i in t {
            sm.uv.push(b.uv[i as usize]);
        }
    }
    Some(PrismaMesh { name: String::new(), matrix: Mat4::IDENTITY, subs: vec![sm], skin_bones: Vec::new(), skin_ibms: Vec::new(), skin_mats: Vec::new() })
}

#[cfg(test)]
mod tests {
    use super::*;

    // ------------------------------------------------------------ builders

    fn mp_int(v: i64) -> Vec<u8> {
        if (0..128).contains(&v) {
            vec![v as u8]
        } else if (-32..0).contains(&v) {
            vec![(256 + v) as u8]
        } else {
            let mut o = vec![0xd2];
            o.extend((v as i32).to_be_bytes());
            o
        }
    }
    fn mp_float(v: f64) -> Vec<u8> {
        let mut o = vec![0xcb];
        o.extend(v.to_be_bytes());
        o
    }
    fn mp_str(s: &str) -> Vec<u8> {
        let mut o = Vec::new();
        if s.len() < 32 {
            o.push(0xa0 | s.len() as u8);
        } else {
            o.push(0xda);
            o.extend((s.len() as u16).to_be_bytes());
        }
        o.extend(s.as_bytes());
        o
    }
    fn mp_arr(items: Vec<Vec<u8>>) -> Vec<u8> {
        let mut o = Vec::new();
        if items.len() < 16 {
            o.push(0x90 | items.len() as u8);
        } else {
            o.push(0xdc);
            o.extend((items.len() as u16).to_be_bytes());
        }
        for it in items {
            o.extend(it);
        }
        o
    }
    fn mp_file(top: Vec<u8>) -> Vec<u8> {
        let mut o = vec![0x14, 0xD3, 0x82, 0x1B];
        o.extend(top);
        o
    }
    fn mp_prop(name: &str, json: &str) -> Vec<u8> {
        mp_arr(vec![mp_str(name), mp_str(json), mp_str("T")])
    }
    fn mp_vec3(x: f64, y: f64, z: f64) -> Vec<u8> {
        mp_arr(vec![mp_float(x), mp_float(y), mp_float(z)])
    }

    fn transform_comp(px: f64, py: f64, pz: f64) -> Vec<u8> {
        mp_arr(vec![
            mp_str("PTransform"),
            mp_arr(vec![
                mp_prop("localPosition", &format!("{{\"x\":{px},\"y\":{py},\"z\":{pz}}}")),
                mp_prop("localEulerAnglesHint", "{\"x\":0,\"y\":0,\"z\":0}"),
                mp_prop("localScale", "{\"x\":1,\"y\":1,\"z\":1}"),
            ]),
        ])
    }

    fn renderer_comp(mat_id: &str, mesh_id: &str, skinned: bool, bones: &[&str]) -> Vec<u8> {
        let ids = bones.iter().map(|b| format!("\"{b}\"")).collect::<Vec<_>>().join(",");
        mp_arr(vec![
            mp_str("PMeshRenderer"),
            mp_arr(vec![
                mp_prop("materials", &format!("{{\"ids\":[\"{mat_id}\"]}}")),
                mp_prop("pMesh", &format!("{{\"id\":\"{mesh_id}\"}}")),
                mp_prop("isSkinned", if skinned { "True" } else { "False" }),
                mp_prop("skinBones", &format!("{{\"ids\":[{ids}]}}")),
                mp_prop("normalBreakAngle", "30"),
            ]),
        ])
    }

    /// One triangle (Unity XY plane) with UVs.
    fn tri_mesh(id: &str, skin: Vec<Vec<u8>>) -> Vec<u8> {
        mp_arr(vec![
            mp_str(id),
            mp_arr(vec![mp_int(0)]),
            mp_arr(vec![mp_int(3)]),
            mp_arr(vec![mp_vec3(0.0, 0.0, 1.0)]),
            mp_arr(vec![mp_int(0), mp_int(1), mp_int(2)]),
            mp_arr(vec![mp_arr(vec![mp_float(0.0), mp_float(0.0)]), mp_arr(vec![mp_float(1.0), mp_float(0.0)]), mp_arr(vec![mp_float(0.0), mp_float(1.0)])]),
            mp_arr(vec![]),
            mp_arr(vec![]),
            mp_arr(vec![mp_vec3(0.0, 0.0, 0.0), mp_vec3(1.0, 0.0, 0.0), mp_vec3(0.0, 1.0, 0.0)]),
            mp_arr(skin),
            mp_arr(vec![]),
        ])
    }

    fn test_content() -> Vec<u8> {
        let obj = mp_arr(vec![
            mp_str("o1"),
            mp_str("Tri"),
            mp_arr(vec![transform_comp(0.0, 0.0, 0.0), renderer_comp("mat1", "m1", false, &[])]),
            mp_str(""),
        ]);
        mp_file(mp_arr(vec![mp_str("o1"), mp_arr(vec![obj]), mp_arr(vec![tri_mesh("m1", vec![])])]))
    }

    fn test_proj() -> Vec<u8> {
        let mat = mp_arr(vec![
            mp_str("mat1"),
            mp_str("Red"),
            mp_arr(vec![mp_prop("color", "{\"r\":1,\"g\":0,\"b\":0,\"a\":1}")]),
        ]);
        let root = mp_arr(vec![mp_str("o1"), mp_str("Root"), mp_arr(vec![])]);
        mp_file(mp_arr(vec![mp_arr(vec![]), mp_arr(vec![root]), mp_arr(vec![mat])]))
    }

    fn mem_files() -> Vec<(String, Vec<u8>)> {
        vec![("proj/project.proj".to_string(), test_proj()), ("proj/content/o1.pobject".to_string(), test_content())]
    }

    // ------------------------------------------------------------ tests

    #[test]
    fn msgpack_roundtrip() {
        let v = mp_arr(vec![mp_int(5), mp_int(-3), mp_float(1.5), mp_str("hi"), mp_arr(vec![mp_int(1)])]);
        match MsgPack::new(&v, 0).read() {
            Mp::Arr(a) => {
                assert_eq!(a.len(), 5);
                assert!(matches!(a[0], Mp::Int(5)));
                assert!(matches!(a[1], Mp::Int(-3)));
                assert!(matches!(a[3], Mp::Str(_)));
            }
            _ => panic!("not an array"),
        }
        assert_eq!(sid(&Mp::Int(7)), "7");
        assert_eq!(sid(&Mp::Float(7.0)), "7");
        assert_eq!(jvec3(&Mp::Str("{\"x\":1,\"y\":2}".into()), 0.0, 0.0, 9.0), [1.0, 2.0, 9.0]);
    }

    #[test]
    fn lz4_block_and_unpack() {
        // "testtest": 4 literals + match len 4 at offset 4.
        let block = vec![0x40, b't', b'e', b's', b't', 0x04, 0x00];
        let mut out = vec![0u8; 8];
        lz4_block(&block, 0, block.len(), &mut out);
        assert_eq!(&out, b"testtest");
        assert!(lz4_block(&block, 0, block.len(), &mut [0u8; 7]).is_none());
        assert!(lz4_block(&[0x40, b'a'], 0, 2, &mut [0u8; 8]).is_none());
        // ext99 single block through lz4_unpack (short literal run).
        let plain = b"HelloPrisma3D!".to_vec();
        let mut lz = vec![(plain.len() as u8) << 4];
        lz.extend(&plain);
        let mut d = vec![0xC7, (lz.len() + 5) as u8, 99, 0xCE];
        d.extend((plain.len() as u32).to_be_bytes());
        d.extend(&lz);
        assert_eq!(lz4_unpack(&d, 0).unwrap(), plain);
        assert!(lz4_unpack(b"junk", 0).is_none());
        assert!(lz4_unpack(&[0xC7, 5, 99], 0).is_none());
    }

    #[test]
    fn project_triangle() {
        let scene = build_scene(&test_proj(), &PrismaFiles::Mem(mem_files())).unwrap();
        assert_eq!(scene.meshes.len(), 1);
        assert_eq!(scene.meshes[0].subs.len(), 1);
        // Corner UVs in emitted (reversed) order, V flipped.
        assert_eq!(scene.meshes[0].subs[0].uv, vec![[0.0, 1.0], [0.0, 0.0], [1.0, 1.0]]);
        let out = scene_to_imported(&scene).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].name, "Tri");
        assert_eq!(out[0].color, Some([1.0, 0.0, 0.0, 1.0]));
        assert_eq!(out[0].matrix, Mat4::IDENTITY);
        let m = &out[0].mesh;
        assert!(m.smooth);
        assert_eq!(m.faces.len(), 1);
        assert_eq!(m.faces[0].len(), 3);
        // Unity (x, y, z) -> scene (-x, -z, y); corners reversed.
        assert_eq!(m.verts[0], Vec3::new(0.0, 0.0, 0.0));
        assert_eq!(m.verts[1], Vec3::new(0.0, 0.0, 1.0));
        assert_eq!(m.verts[2], Vec3::new(-1.0, 0.0, 0.0));
        let n = m.face_normal(&m.faces[0]);
        assert!((n - Vec3::new(0.0, -1.0, 0.0)).length() < 1e-5, "{n}");
    }

    #[test]
    fn lone_pobject_imports() {
        let out = read(&test_content(), None, "tri").unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].name, "Tri");
        assert_eq!(out[0].color, None); // no materials on its own
    }

    #[test]
    fn skin_parsed() {
        let skin_v = || mp_arr(vec![mp_int(0), mp_int(0), mp_int(0), mp_int(0), mp_float(1.0), mp_float(0.0), mp_float(0.0), mp_float(0.0)]);
        let ident: Vec<Vec<u8>> = (0..16).map(|i| mp_float(if i % 5 == 0 { 1.0 } else { 0.0 })).collect();
        // Rebuild content with a bone + skinned renderer.
        let bone = mp_arr(vec![mp_str("b1"), mp_str("Bone"), mp_arr(vec![mp_arr(vec![mp_str("PBone"), mp_arr(vec![])])]), mp_str("")]);
        let obj = mp_arr(vec![
            mp_str("o1"),
            mp_str("Skinned"),
            mp_arr(vec![transform_comp(0.0, 0.0, 0.0), renderer_comp("mat1", "m1", true, &["b1"])]),
            mp_str(""),
        ]);
        let skin = mp_arr(vec![skin_v(), skin_v(), skin_v()]);
        let mesh = mp_arr(vec![
            mp_str("m1"),
            mp_arr(vec![mp_int(0)]),
            mp_arr(vec![mp_int(3)]),
            mp_arr(vec![mp_vec3(0.0, 0.0, 1.0)]),
            mp_arr(vec![mp_int(0), mp_int(1), mp_int(2)]),
            mp_arr(vec![]),
            mp_arr(vec![]),
            mp_arr(vec![]),
            mp_arr(vec![mp_vec3(0.0, 0.0, 0.0), mp_vec3(1.0, 0.0, 0.0), mp_vec3(0.0, 1.0, 0.0)]),
            skin,
            mp_arr(vec![mp_arr(ident)]),
        ]);
        let content = mp_file(mp_arr(vec![mp_str("o1"), mp_arr(vec![bone, obj]), mp_arr(vec![mesh])]));
        let files = vec![("proj/project.proj".to_string(), test_proj()), ("proj/content/o1.pobject".to_string(), content)];
        let scene = build_scene(&test_proj(), &PrismaFiles::Mem(files)).unwrap();
        assert_eq!(scene.meshes[0].skin_bones, vec!["o1/b1".to_string()]);
        assert_eq!(scene.meshes[0].skin_ibms.len(), 1);
        assert_eq!(scene.meshes[0].skin_ibms[0], Mat4::IDENTITY);
        assert_eq!(scene.meshes[0].subs[0].joints, vec![[0, 0, 0, 0], [0, 0, 0, 0], [0, 0, 0, 0]]);
        assert_eq!(scene.meshes[0].subs[0].weights, vec![[1.0, 0.0, 0.0, 0.0], [1.0, 0.0, 0.0, 0.0], [1.0, 0.0, 0.0, 0.0]]);
    }

    /// A skinned triangle bound at the origin to a bone that now sits 2 m
    /// up (Unity Z): it imports posed like Prisma3D shows it, with an
    /// armature, weights, UVs, its material, all in one group.
    #[test]
    fn skinned_project_imports_bones_uvs_material_and_group() {
        let skin_v = || mp_arr(vec![mp_int(0), mp_int(0), mp_int(0), mp_int(0), mp_float(1.0), mp_float(0.0), mp_float(0.0), mp_float(0.0)]);
        let ident: Vec<Vec<u8>> = (0..16).map(|i| mp_float(if i % 5 == 0 { 1.0 } else { 0.0 })).collect();
        let bone = mp_arr(vec![
            mp_str("b1"),
            mp_str("Spine"),
            mp_arr(vec![transform_comp(0.0, 0.0, 2.0), mp_arr(vec![mp_str("PBone"), mp_arr(vec![])])]),
            mp_str("o1"),
        ]);
        let obj = mp_arr(vec![
            mp_str("o1"),
            mp_str("Body"),
            mp_arr(vec![transform_comp(0.0, 0.0, 0.0), renderer_comp("mat1", "m1", true, &["b1"])]),
            mp_str(""),
        ]);
        let mut mesh = tri_mesh("m1", vec![skin_v(), skin_v(), skin_v()]);
        // Bind pose: identity (bone at the origin when skinned).
        let last = mesh.len();
        mesh.truncate(last - 1);
        mesh.extend(mp_arr(vec![mp_arr(ident)]));
        let content = mp_file(mp_arr(vec![mp_str("o1"), mp_arr(vec![bone, obj]), mp_arr(vec![mesh])]));
        let files = vec![("proj/project.proj".to_string(), test_proj()), ("proj/content/o1.pobject".to_string(), content)];
        let out = into_scene(build_scene(&test_proj(), &PrismaFiles::Mem(files)).unwrap()).unwrap();
        assert_eq!(out.meshes.len(), 1);
        let m = &out.meshes[0];
        // Unity (x, y, z) -> (-x, -z, y); the bone moved it 2 m along -Y.
        let world: Vec<Vec3> = m.mesh.verts.iter().map(|v| m.matrix.transform_point3(*v)).collect();
        for want in [Vec3::new(0.0, -2.0, 0.0), Vec3::new(-1.0, -2.0, 0.0), Vec3::new(0.0, -2.0, 1.0)] {
            assert!(world.iter().any(|w| w.abs_diff_eq(want, 1e-5)), "{world:?}");
        }
        assert_eq!(m.mesh.uvs.len(), 1, "UVs kept");
        assert_eq!(m.material.as_ref().unwrap().base_color, [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(out.rigs.len(), 1);
        let rig = &out.rigs[0];
        assert_eq!(rig.armature.bones.len(), 1);
        assert_eq!(rig.armature.bones[0].name, "Spine");
        assert!(rig.armature.bones[0].head.abs_diff_eq(Vec3::new(0.0, -2.0, 0.0), 1e-5));
        assert_eq!(rig.skins.len(), 1);
        assert_eq!(rig.skins[0].1["Spine"], vec![1.0; 3]);
        assert_eq!(out.groups.len(), 1);
        assert_eq!(out.groups[0].rig, Some(0));
        assert_eq!(out.groups[0].meshes, vec![0]);
    }

    #[test]
    fn primitive_cube() {
        let obj = mp_arr(vec![
            mp_str("o1"),
            mp_str("Cube"),
            mp_arr(vec![
                transform_comp(0.0, 0.0, 0.0),
                renderer_comp("mat1", "missing", false, &[]),
                mp_arr(vec![mp_str("Primitives.PrimitiveCube"), mp_arr(vec![])]),
            ]),
            mp_str(""),
        ]);
        let content = mp_file(mp_arr(vec![mp_str("o1"), mp_arr(vec![obj]), mp_arr(vec![])]));
        let files = vec![("proj/project.proj".to_string(), test_proj()), ("proj/content/o1.pobject".to_string(), content)];
        let out = scene_to_imported(&build_scene(&test_proj(), &PrismaFiles::Mem(files)).unwrap()).unwrap();
        assert_eq!(out.len(), 1);
        let m = &out[0].mesh;
        assert_eq!(m.faces.len(), 12);
        assert_eq!(m.verts.len(), 24);
        let (lo, hi) = m.bounds().unwrap();
        assert!((lo - Vec3::splat(-0.5)).length() < 1e-5, "{lo}");
        assert!((hi - Vec3::splat(0.5)).length() < 1e-5, "{hi}");
        // Outward faces.
        let c = (lo + hi) / 2.0;
        for f in &m.faces {
            assert!(m.face_normal(f).dot(m.face_center(f) - c) > 1e-6);
        }
    }

    #[test]
    fn missing_content_errors() {
        let files = vec![("proj/project.proj".to_string(), test_proj())];
        let err = build_scene(&test_proj(), &PrismaFiles::Mem(files)).err().unwrap();
        assert!(err.contains("pobject"), "{err}");
    }

    #[test]
    fn rejects() {
        assert!(read(b"junkjunkjunkjunk", None, "x").is_err());
        assert!(read(b"", None, "x").is_err());
        // Valid magic, corrupt body.
        assert!(read(&[0x14, 0xD3, 0x82, 0x1B, 0x91, 0x00], None, "x").is_err());
    }

    // ------------------------------------------------------------ zip

    fn test_zip(files: &[(&str, &[u8], bool)]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, data, deflate) in files {
            let local = out.len();
            let comp = if *deflate { miniz_oxide::deflate::compress_to_vec(data, 6) } else { data.to_vec() };
            out.extend(b"PK\x03\x04");
            out.extend(20u16.to_le_bytes());
            out.extend(0u16.to_le_bytes());
            out.extend(if *deflate { 8u16 } else { 0u16 }.to_le_bytes());
            out.extend(0u32.to_le_bytes());
            out.extend(0u32.to_le_bytes());
            out.extend((comp.len() as u32).to_le_bytes());
            out.extend((data.len() as u32).to_le_bytes());
            out.extend((name.len() as u16).to_le_bytes());
            out.extend(0u16.to_le_bytes());
            out.extend(name.as_bytes());
            out.extend(&comp);
            central.extend(b"PK\x01\x02");
            central.extend(0u16.to_le_bytes());
            central.extend(20u16.to_le_bytes());
            central.extend(0u16.to_le_bytes());
            central.extend(if *deflate { 8u16 } else { 0u16 }.to_le_bytes());
            central.extend(0u32.to_le_bytes());
            central.extend(0u32.to_le_bytes());
            central.extend((comp.len() as u32).to_le_bytes());
            central.extend((data.len() as u32).to_le_bytes());
            central.extend((name.len() as u16).to_le_bytes());
            central.extend(0u16.to_le_bytes());
            central.extend(0u16.to_le_bytes());
            central.extend(0u16.to_le_bytes());
            central.extend(0u16.to_le_bytes());
            central.extend(0u32.to_le_bytes());
            central.extend((local as u32).to_le_bytes());
            central.extend(name.as_bytes());
        }
        let cd_off = out.len();
        out.extend(&central);
        out.extend(b"PK\x05\x06");
        out.extend(0u32.to_le_bytes());
        out.extend((files.len() as u16).to_le_bytes());
        out.extend((files.len() as u16).to_le_bytes());
        out.extend((central.len() as u32).to_le_bytes());
        out.extend((cd_off as u32).to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out
    }

    #[test]
    fn zip_stored_deflated_and_traversal() {
        let z = test_zip(&[
            ("a.txt", b"stored", false),
            ("b.txt", b"deflated deflated deflated deflated", true),
            ("../evil.txt", b"no", false),
            ("/abs.txt", b"no", false),
            ("dir/", b"", false),
        ]);
        let files = unzip(&z).unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files[0], ("a.txt".to_string(), b"stored".to_vec()));
        assert_eq!(files[1].0, "b.txt");
        assert!(unzip(b"junk").is_err());
        assert!(unzip(&z[..20]).is_err());
    }

    #[test]
    fn prisma_end_to_end() {
        let z = test_zip(&[
            ("proj/project.proj", &test_proj(), false),
            ("proj/content/o1.pobject", &test_content(), true),
            ("proj/res/tex.png", b"\x89PNG....", false),
        ]);
        let mut altered = z;
        altered[0] = 0x60;
        assert!(is_altered_zip(&altered));
        let out = read(&altered, None, "project").unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].name, "Tri");
        assert_eq!(out[0].color, Some([1.0, 0.0, 0.0, 1.0]));
        // No .proj inside.
        let z2 = test_zip(&[("x.txt", b"hi", false)]);
        assert!(read(&z2, None, "x").is_err());
    }
}
