//! FBX (binary and ASCII): meshes, node hierarchy/placement, base colors.
//!
//! A small reader in the spirit of ufbx (MIT, the reader the Unity version
//! uses): units and file axes are honoured, node transforms follow the FBX
//! pivot/rotation-order chain, geometry transforms stay on the node, and
//! n-gons keep their shape. UVs, textures, skins and animations are parsed
//! into intermediate types (issues #1 and #3 will wire them to the scene).

use super::rigged::{armature_from_joints, weights_by_name, ImportedRig, ImportedScene, Joint};
use super::{y_to_z_matrix, Imported};
use crate::mesh::Mesh;
use glam::{Mat4, Vec3};
use std::collections::HashMap;
use std::path::Path;

const MAX_NODES: usize = 1_000_000;
const MAX_DEPTH: usize = 256;
const MAX_ARRAY_ELEMS: usize = 128_000_000;
const MAX_ASCII_NUMBERS: usize = 32_000_000;
const DECOMPRESS_LIMIT: usize = 512 * 1024 * 1024;

// ---------------------------------------------------------------- DOM

#[derive(Debug, Clone)]
enum Prop {
    Bool(bool),
    I16(i16),
    I32(i32),
    I64(i64),
    F32(f32),
    F64(f64),
    Str(String),
    Raw(Vec<u8>),
    I32A(Vec<i32>),
    I64A(Vec<i64>),
    F32A(Vec<f32>),
    F64A(Vec<f64>),
}

impl Prop {
    fn as_i64(&self) -> Option<i64> {
        match self {
            Prop::Bool(b) => Some(*b as i64),
            Prop::I16(v) => Some(*v as i64),
            Prop::I32(v) => Some(*v as i64),
            Prop::I64(v) => Some(*v),
            Prop::F32(v) => Some(*v as i64),
            Prop::F64(v) => Some(*v as i64),
            _ => None,
        }
    }
    fn as_f64(&self) -> Option<f64> {
        match self {
            Prop::Bool(b) => Some(*b as i64 as f64),
            Prop::I16(v) => Some(*v as f64),
            Prop::I32(v) => Some(*v as f64),
            Prop::I64(v) => Some(*v as f64),
            Prop::F32(v) => Some(*v as f64),
            Prop::F64(v) => Some(*v),
            _ => None,
        }
    }
    fn as_str(&self) -> Option<&str> {
        match self {
            Prop::Str(s) => Some(s),
            _ => None,
        }
    }
    fn as_i64s(&self) -> Option<Vec<i64>> {
        match self {
            Prop::I32A(v) => Some(v.iter().map(|&x| x as i64).collect()),
            Prop::I64A(v) => Some(v.clone()),
            Prop::F32A(v) => Some(v.iter().map(|&x| x as i64).collect()),
            Prop::F64A(v) => Some(v.iter().map(|&x| x as i64).collect()),
            s => s.as_i64().map(|v| vec![v]),
        }
    }
    fn as_f64s(&self) -> Option<Vec<f64>> {
        match self {
            Prop::I32A(v) => Some(v.iter().map(|&x| x as f64).collect()),
            Prop::I64A(v) => Some(v.iter().map(|&x| x as f64).collect()),
            Prop::F32A(v) => Some(v.iter().map(|&x| x as f64).collect()),
            Prop::F64A(v) => Some(v.clone()),
            s => s.as_f64().map(|v| vec![v]),
        }
    }
    fn as_f64s_cow(&self) -> Option<std::borrow::Cow<'_, [f64]>> {
        use std::borrow::Cow;
        match self {
            Prop::F64A(v) => Some(Cow::Borrowed(v)),
            _ => self.as_f64s().map(Cow::Owned),
        }
    }
    fn as_i64s_cow(&self) -> Option<std::borrow::Cow<'_, [i64]>> {
        use std::borrow::Cow;
        match self {
            Prop::I64A(v) => Some(Cow::Borrowed(v)),
            _ => self.as_i64s().map(Cow::Owned),
        }
    }
    fn numeric_len(&self) -> Option<usize> {
        match self {
            Prop::I32A(v) => Some(v.len()),
            Prop::I64A(v) => Some(v.len()),
            Prop::F32A(v) => Some(v.len()),
            Prop::F64A(v) => Some(v.len()),
            Prop::Bool(_) | Prop::I16(_) | Prop::I32(_) | Prop::I64(_) | Prop::F32(_) | Prop::F64(_) => Some(1),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct FbxNode {
    name: String,
    props: Vec<Prop>,
    children: Vec<FbxNode>,
}

impl FbxNode {
    fn child(&self, name: &str) -> Option<&FbxNode> {
        self.children.iter().find(|c| c.name == name)
    }
    fn children<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a FbxNode> {
        self.children.iter().filter(move |c| c.name == name)
    }
    fn prop(&self, i: usize) -> Option<&Prop> {
        self.props.get(i)
    }
    /// `Properties70` rows as (name, values): `P: "Lcl Translation",
    /// "Lcl Translation", "", "A", 0, 0, 0`.
    fn props70(&self) -> HashMap<&str, &[Prop]> {
        let mut m = HashMap::new();
        if let Some(p70) = self.child("Properties70") {
            for p in p70.children("P") {
                if let Some(Prop::Str(name)) = p.props.first() {
                    // Values start after name, type, subtype?, flags.
                    let vals = p.props.get(4..).unwrap_or(&[]);
                    m.insert(name.as_str(), vals);
                }
            }
        }
        m
    }
    fn prop_vec3(&self, props: &HashMap<&str, &[Prop]>, key: &str, def: [f64; 3]) -> [f64; 3] {
        match props.get(key) {
            Some(v) if v.len() >= 3 => [v[0].as_f64().unwrap_or(def[0]), v[1].as_f64().unwrap_or(def[1]), v[2].as_f64().unwrap_or(def[2])],
            _ => def,
        }
    }
    fn prop_f64(&self, props: &HashMap<&str, &[Prop]>, key: &str, def: f64) -> f64 {
        props.get(key).and_then(|v| v.first()).and_then(|p| p.as_f64()).unwrap_or(def)
    }
    fn prop_i64(&self, props: &HashMap<&str, &[Prop]>, key: &str, def: i64) -> i64 {
        props.get(key).and_then(|v| v.first()).and_then(|p| p.as_i64()).unwrap_or(def)
    }
}

// ---------------------------------------------------------------- entry point

pub fn read(bytes: &[u8], dir: Option<&Path>, name: &str) -> Result<Vec<Imported>, String> {
    convert(&parse_doc(bytes)?, dir, name)
}

fn parse_doc(bytes: &[u8]) -> Result<FbxNode, String> {
    if bytes.starts_with(b"Kaydara FBX Binary") {
        parse_binary(bytes)
    } else {
        let head = String::from_utf8_lossy(bytes.get(..512.min(bytes.len())).unwrap_or(&[]));
        if !head.contains("FBXHeaderExtension") && !head.trim_start().starts_with("; FBX") {
            return Err("not an FBX file".into());
        }
        parse_ascii(bytes)
    }
}

// ---------------------------------------------------------------- binary format

fn u32_at(b: &[u8], o: usize) -> Result<u32, String> {
    b.get(o..o + 4).ok_or_else(|| "FBX file truncated".to_string()).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}
fn u64_at(b: &[u8], o: usize) -> Result<u64, String> {
    b.get(o..o + 8)
        .ok_or_else(|| "FBX file truncated".to_string())
        .map(|s| u64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]))
}

struct Bin<'a> {
    b: &'a [u8],
    wide: bool,
    nodes: usize,
}

fn parse_binary(bytes: &[u8]) -> Result<FbxNode, String> {
    if bytes.len() < 27 {
        return Err("FBX file truncated".into());
    }
    let version = u32_at(bytes, 23)? as usize;
    if !(6000..=8000).contains(&version) {
        return Err(format!("unsupported FBX version {version}"));
    }
    let mut r = Bin { b: bytes, wide: version >= 7500, nodes: 0 };
    let mut root = FbxNode { name: String::new(), props: Vec::new(), children: Vec::new() };
    let mut o = 27;
    while o < bytes.len() {
        match r.node(o, 0)? {
            None => break,
            Some((n, end)) => {
                root.children.push(n);
                o = end;
                if end == 0 {
                    break;
                }
            }
        }
    }
    Ok(root)
}

impl Bin<'_> {
    fn node(&mut self, o: usize, depth: usize) -> Result<Option<(FbxNode, usize)>, String> {
        if depth > MAX_DEPTH {
            return Err("FBX nesting too deep".into());
        }
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return Err("FBX file has too many nodes".into());
        }
        let (end, nprops, _plen) = if self.wide {
            (u64_at(self.b, o)? as usize, u64_at(self.b, o + 8)? as usize, u64_at(self.b, o + 16)? as usize)
        } else {
            (u32_at(self.b, o)? as usize, u32_at(self.b, o + 4)? as usize, u32_at(self.b, o + 8)? as usize)
        };
        if end == 0 {
            return Ok(None);
        }
        if end > self.b.len() || end <= o {
            return Err("FBX node out of bounds".into());
        }
        let mut p = o + if self.wide { 24 } else { 12 };
        let nlen = *self.b.get(p).ok_or_else(|| "FBX file truncated".to_string())? as usize;
        p += 1;
        let nend = p + nlen;
        if nend > end {
            return Err("FBX node out of bounds".into());
        }
        let name = String::from_utf8_lossy(self.b.get(p..nend).ok_or_else(|| "FBX file truncated".to_string())?).into_owned();
        p = nend;
        let mut props = Vec::with_capacity(nprops.min(64));
        for _ in 0..nprops {
            let (prop, next) = self.prop(p, end)?;
            props.push(prop);
            p = next;
        }
        let mut children = Vec::new();
        while p < end {
            // A null record ends the child list; anything else is a node.
            let is_null = if self.wide {
                self.b.get(p..p + 25).is_some_and(|s| s.iter().all(|&x| x == 0))
            } else {
                self.b.get(p..p + 13).is_some_and(|s| s.iter().all(|&x| x == 0))
            };
            if is_null {
                break;
            }
            match self.node(p, depth + 1)? {
                None => break,
                Some((n, next)) => {
                    if next <= p || next > end {
                        return Err("FBX node out of bounds".into());
                    }
                    children.push(n);
                    p = next;
                }
            }
        }
        Ok(Some((FbxNode { name, props, children }, end)))
    }

    fn prop(&self, o: usize, end: usize) -> Result<(Prop, usize), String> {
        let t = *self.b.get(o).ok_or_else(|| "FBX file truncated".to_string())?;
        let p = o + 1;
        let fail = || "FBX file truncated".to_string();
        let prop = match t {
            b'Y' => Prop::I16(i16::from_le_bytes(self.b.get(p..p + 2).ok_or_else(fail)?.try_into().unwrap())),
            b'C' => Prop::Bool(*self.b.get(p).ok_or_else(fail)? != 0),
            b'I' => Prop::I32(i32::from_le_bytes(self.b.get(p..p + 4).ok_or_else(fail)?.try_into().unwrap())),
            b'F' => Prop::F32(f32::from_le_bytes(self.b.get(p..p + 4).ok_or_else(fail)?.try_into().unwrap())),
            b'D' => Prop::F64(f64::from_le_bytes(self.b.get(p..p + 8).ok_or_else(fail)?.try_into().unwrap())),
            b'L' => Prop::I64(i64::from_le_bytes(self.b.get(p..p + 8).ok_or_else(fail)?.try_into().unwrap())),
            b'S' | b'R' => {
                let n = u32_at(self.b, p)? as usize;
                let s = self.b.get(p + 4..p + 4 + n).ok_or_else(fail)?;
                if p + 4 + n > end {
                    return Err("FBX property out of bounds".into());
                }
                if t == b'S' {
                    Prop::Str(String::from_utf8_lossy(s).into_owned())
                } else {
                    Prop::Raw(s.to_vec())
                }
            }
            b'f' | b'd' | b'l' | b'i' | b'b' => return self.array(t, p, end),
            _ => return Err(format!("unknown FBX property type '{t}'")),
        };
        let size = match t {
            b'Y' => 2,
            b'C' => 1,
            b'I' | b'F' => 4,
            b'D' | b'L' => 8,
            _ => 4 + u32_at(self.b, p)? as usize,
        };
        Ok((prop, p + size))
    }

    fn array(&self, t: u8, o: usize, end: usize) -> Result<(Prop, usize), String> {
        let n = u32_at(self.b, o)? as usize;
        let enc = u32_at(self.b, o + 4)?;
        let clen = u32_at(self.b, o + 8)? as usize;
        let esize = match t {
            b'f' | b'i' => 4,
            b'd' | b'l' => 8,
            _ => 1,
        };
        if n > MAX_ARRAY_ELEMS {
            return Err("FBX array too large".into());
        }
        let raw = self.b.get(o + 12..o + 12 + clen).ok_or_else(|| "FBX file truncated".to_string())?;
        if o + 12 + clen > end {
            return Err("FBX property out of bounds".into());
        }
        let data: std::borrow::Cow<'_, [u8]> = if enc == 1 {
            std::borrow::Cow::Owned(
                miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(raw, DECOMPRESS_LIMIT)
                    .map_err(|_| "FBX zlib data is corrupt".to_string())?,
            )
        } else if enc == 0 {
            std::borrow::Cow::Borrowed(raw)
        } else {
            return Err("unknown FBX array encoding".into());
        };
        if data.len() != n * esize {
            return Err("FBX array size mismatch".into());
        }
        let prop = match t {
            b'f' => Prop::F32A(data.as_chunks::<4>().0.iter().map(|s| f32::from_le_bytes(*s)).collect()),
            b'd' => Prop::F64A(data.as_chunks::<8>().0.iter().map(|s| f64::from_le_bytes(*s)).collect()),
            b'l' => Prop::I64A(data.as_chunks::<8>().0.iter().map(|s| i64::from_le_bytes(*s)).collect()),
            b'i' => Prop::I32A(data.as_chunks::<4>().0.iter().map(|s| i32::from_le_bytes(*s)).collect()),
            _ => Prop::I32A(data.iter().map(|&x| x as i32).collect()),
        };
        Ok((prop, o + 12 + clen))
    }
}

// ---------------------------------------------------------------- ASCII format

struct Ascii<'a> {
    b: &'a [u8],
    pos: usize,
    nodes: usize,
    numbers: usize,
}

fn parse_ascii(bytes: &[u8]) -> Result<FbxNode, String> {
    let mut r = Ascii { b: bytes, pos: 0, nodes: 0, numbers: 0 };
    let mut root = FbxNode::default();
    r.nodes_into(&mut root.children, 0)?;
    if root.children.is_empty() {
        return Err("not an FBX file".into());
    }
    Ok(root)
}

impl Ascii<'_> {
    fn peek(&self) -> Option<u8> {
        self.b.get(self.pos).copied()
    }
    fn ws(&mut self) {
        while let Some(c) = self.peek() {
            if c == b';' {
                while !matches!(self.peek(), None | Some(b'\n')) {
                    self.pos += 1;
                }
            } else if c.is_ascii_whitespace() {
                self.pos += 1;
            } else {
                break;
            }
        }
    }
    fn byte(&mut self, want: u8) -> Result<(), String> {
        self.ws();
        if self.peek() == Some(want) {
            self.pos += 1;
            Ok(())
        } else {
            Err(format!("expected '{}' in FBX file", want as char))
        }
    }
    fn ident(&mut self) -> Result<String, String> {
        self.ws();
        let s = self.pos;
        while self.peek().is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_') {
            self.pos += 1;
        }
        if self.pos == s {
            return Err("expected a name in FBX file".into());
        }
        Ok(String::from_utf8_lossy(&self.b[s..self.pos]).into_owned())
    }
    fn string(&mut self) -> Result<String, String> {
        self.byte(b'"')?;
        let mut o = Vec::new();
        while let Some(c) = self.peek() {
            if c == b'"' {
                self.pos += 1;
                break;
            }
            self.pos += 1;
            if c == b'\\' {
                let e = self.peek().ok_or_else(|| "FBX file truncated".to_string())?;
                self.pos += 1;
                o.push(match e {
                    b'n' => b'\n',
                    b't' => b'\t',
                    b'r' => b'\r',
                    _ => e,
                });
            } else {
                o.push(c);
            }
        }
        Ok(String::from_utf8_lossy(&o).into_owned())
    }
    /// A number and whether it uses integer syntax.
    fn number(&mut self) -> Result<(f64, bool), String> {
        self.ws();
        let s = self.pos;
        if matches!(self.peek(), Some(b'-' | b'+')) {
            self.pos += 1;
        }
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.pos += 1;
        }
        let mut is_int = true;
        if self.peek() == Some(b'.') {
            is_int = false;
            self.pos += 1;
            while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            is_int = false;
            self.pos += 1;
            if matches!(self.peek(), Some(b'-' | b'+')) {
                self.pos += 1;
            }
            while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        if self.pos == s {
            return Err("expected a number in FBX file".into());
        }
        self.numbers += 1;
        if self.numbers > MAX_ASCII_NUMBERS {
            return Err("FBX file has too many numbers".into());
        }
        let v: f64 = std::str::from_utf8(&self.b[s..self.pos]).unwrap_or("0").parse().unwrap_or(0.0);
        Ok((v, is_int))
    }
    /// `*123 { a: 1, 2, 3 }`.
    fn array(&mut self) -> Result<Prop, String> {
        self.byte(b'*')?;
        self.ws();
        let s = self.pos;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.pos += 1;
        }
        let want: usize = std::str::from_utf8(self.b.get(s..self.pos).unwrap_or(&[])).unwrap_or("0").parse().unwrap_or(0);
        self.byte(b'{')?;
        let tag = self.ident()?;
        if tag != "a" {
            return Err("bad FBX array".into());
        }
        self.byte(b':')?;
        let mut floats = Vec::with_capacity(want.min(1_000_000));
        let mut all_int = true;
        loop {
            self.ws();
            if self.peek() == Some(b'}') {
                self.pos += 1;
                break;
            }
            let (v, is_int) = self.number()?;
            all_int &= is_int;
            floats.push(v);
            if floats.len() > MAX_ARRAY_ELEMS {
                return Err("FBX array too large".into());
            }
            self.ws();
            if self.peek() == Some(b',') {
                self.pos += 1;
            } else if self.peek() != Some(b'}') {
                return Err("expected ',' in FBX array".into());
            }
        }
        if want > 0 && floats.len() != want {
            return Err("FBX array size mismatch".into());
        }
        Ok(if all_int { Prop::I64A(floats.iter().map(|&v| v as i64).collect()) } else { Prop::F64A(floats) })
    }
    /// One property, or `None` when the next node starts (`Name:`).
    fn prop(&mut self) -> Result<Option<Prop>, String> {
        self.ws();
        match self.peek() {
            Some(b'"') => Ok(Some(Prop::Str(self.string()?))),
            Some(b'*') => self.array().map(Some),
            Some(c) if c.is_ascii_digit() || c == b'-' || c == b'+' || c == b'.' => {
                let (v, is_int) = self.number()?;
                Ok(Some(if is_int { Prop::I64(v as i64) } else { Prop::F64(v) }))
            }
            Some(c) if c.is_ascii_alphabetic() || c == b'_' => {
                let save = self.pos;
                let w = self.ident()?;
                self.ws();
                if self.peek() == Some(b':') {
                    self.pos = save;
                    Ok(None)
                } else {
                    Ok(Some(Prop::Str(w)))
                }
            }
            _ => Err("expected a value in FBX file".into()),
        }
    }
    fn node(&mut self, depth: usize) -> Result<FbxNode, String> {
        if depth > MAX_DEPTH {
            return Err("FBX nesting too deep".into());
        }
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return Err("FBX file has too many nodes".into());
        }
        let name = self.ident()?;
        self.byte(b':')?;
        let mut props = Vec::new();
        loop {
            self.ws();
            match self.peek() {
                None | Some(b'{') => break,
                _ => match self.prop()? {
                    Some(p) => {
                        props.push(p);
                        self.ws();
                        if self.peek() == Some(b',') {
                            self.pos += 1;
                        } else {
                            break;
                        }
                    }
                    None => break,
                },
            }
            if props.len() > 1024 {
                return Err("FBX node has too many properties".into());
            }
        }
        let mut children = Vec::new();
        self.ws();
        if self.peek() == Some(b'{') {
            self.pos += 1;
            self.nodes_into(&mut children, depth + 1)?;
            self.byte(b'}')?;
        }
        Ok(FbxNode { name, props, children })
    }
    fn nodes_into(&mut self, out: &mut Vec<FbxNode>, depth: usize) -> Result<(), String> {
        loop {
            self.ws();
            match self.peek() {
                None | Some(b'}') => break,
                Some(c) if c.is_ascii_alphabetic() || c == b'_' => out.push(self.node(depth)?),
                _ => return Err("expected a node in FBX file".into()),
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------- interpretation

struct ObjInfo {
    id: i64,
    name: String,
    class: String,
    subtype: String,
    node: usize, // index into the Objects children
}

struct Model {
    source: FbxNode,
    name: String,
    parent: Option<usize>,
    geom: Option<usize>,
    local: Mat4,    // file space
    geom_mat: Mat4, // geometric transform, file space
    mats: Vec<usize>,
    is_bone: bool,
}

struct Geom {
    verts: Vec<Vec3>, // raw file space
    polys: Vec<Vec<u32>>,
    mat_of_poly: Vec<usize>, // slot into the model's material list
    smooth: bool,
    #[allow(dead_code)] // TODO(#3): per-corner UVs, resolved from the layer.
    uvs: Option<Vec<[f32; 2]>>,
    skin: Option<Skin>,
}

struct Skin {
    clusters: Vec<Cluster>,
}

struct Cluster {
    bone: Option<usize>,
    indexes: Vec<i32>,
    weights: Vec<f32>,
    #[allow(dead_code)] // Kept for retargeting / bind fixes (issue #18).
    mesh_to_bone: Mat4,
    /// The bone's world matrix when the skin was bound (file space).
    link: Option<Mat4>,
}

#[allow(dead_code)] // TODO(#3): emission, metalness, roughness, textures.
struct FbxMat {
    name: String,
    color: Option<[f32; 4]>,
    emission: [f32; 3],
    metallic: f32,
    roughness: f32,
    texture: Option<usize>,
}

#[allow(dead_code)] // TODO(#3): texture bytes and file names.
struct FbxTexture {
    name: String,
    file: String,
    rel: String,
    data: Option<Vec<u8>>,
}

struct FbxAnim {
    name: String,
    begin: f64,
    end: f64,
    curves: Vec<AnimCurve>,
}

struct AnimCurve {
    model: usize,
    property: String,
    channel: usize,
    keys: Vec<(f64, f32)>, // seconds, value
}

fn clean_name(attr: &str) -> String {
    let s = attr.split('\0').next().unwrap_or(attr);
    s.rsplit("::").next().unwrap_or(s).to_string()
}

fn fbx_time(ticks: i64) -> f64 {
    ticks as f64 / 46_186_158_000.0
}

/// Euler degrees to matrix. Like ufbx, order ABC means Rc·Rb·Ra.
fn euler_mat(e: [f64; 3], order: i64) -> Mat4 {
    let (x, y, z) = (e[0].to_radians() as f32, e[1].to_radians() as f32, e[2].to_radians() as f32);
    let rx = Mat4::from_rotation_x(x);
    let ry = Mat4::from_rotation_y(y);
    let rz = Mat4::from_rotation_z(z);
    match order {
        1 => ry * rz * rx, // XZY
        2 => rx * rz * ry, // YZX
        3 => rz * rx * ry, // YXZ
        4 => ry * rx * rz, // ZXY
        5 => rx * ry * rz, // ZYX
        _ => rz * ry * rx, // XYZ
    }
}

/// Pre-extracted static FBX transform chain so animated frames avoid
/// re-parsing `Properties70` and re-multiplying constant pivot/offset matrices.
#[derive(Clone, Copy)]
struct ModelXform {
    t: [f64; 3],
    r: [f64; 3],
    s: [f64; 3],
    order: i64,
    pre_chain: Mat4,
    post_chain: Mat4,
    sp_inv: Mat4,
}

impl ModelXform {
    fn from_node(node: &FbxNode) -> Self {
        let p = node.props70();
        let v = |k: &str, d: [f64; 3]| node.prop_vec3(&p, k, d);
        let t = v("Lcl Translation", [0.0; 3]);
        let r = v("Lcl Rotation", [0.0; 3]);
        let s = v("Lcl Scaling", [1.0; 3]);
        let order = node.prop_i64(&p, "RotationOrder", 0);
        let rp = v("RotationPivot", [0.0; 3]);
        let ro = v("RotationOffset", [0.0; 3]);
        let sp = v("ScalingPivot", [0.0; 3]);
        let so = v("ScalingOffset", [0.0; 3]);
        let pre = euler_mat(v("PreRotation", [0.0; 3]), 0);
        let post = euler_mat(v("PostRotation", [0.0; 3]), 0);
        let t3 = |a: [f64; 3]| Mat4::from_translation(Vec3::new(a[0] as f32, a[1] as f32, a[2] as f32));
        Self {
            t,
            r,
            s,
            order,
            pre_chain: t3(ro) * t3(rp) * pre,
            post_chain: post.inverse() * t3([-rp[0], -rp[1], -rp[2]]) * t3(so) * t3(sp),
            sp_inv: t3([-sp[0], -sp[1], -sp[2]]),
        }
    }

    #[inline]
    fn eval(&self, t: [f64; 3], r: [f64; 3], s: [f64; 3]) -> Mat4 {
        Mat4::from_translation(Vec3::new(t[0] as f32, t[1] as f32, t[2] as f32))
            * self.pre_chain
            * euler_mat(r, self.order)
            * self.post_chain
            * Mat4::from_scale(Vec3::new(s[0] as f32, s[1] as f32, s[2] as f32))
            * self.sp_inv
    }
}

/// The FBX node chain: T·Roff·Rp·Rpre·R·Rpost⁻¹·Rp⁻¹·Soff·Sp·S·Sp⁻¹.
/// (Scale inheritance and the rare SphericXYZ order are not handled.)
fn node_local(node: &FbxNode) -> Mat4 {
    let xf = ModelXform::from_node(node);
    xf.eval(xf.t, xf.r, xf.s)
}

#[cfg(test)]
fn animated_local(node: &FbxNode, values: &[(&str, usize, f32)]) -> Mat4 {
    let xf = ModelXform::from_node(node);
    let (mut t, mut r, mut s) = (xf.t, xf.r, xf.s);
    for &(property, axis, value) in values {
        match property {
            "Lcl Translation" => t[axis] = value as f64,
            "Lcl Rotation" => r[axis] = value as f64,
            "Lcl Scaling" => s[axis] = value as f64,
            _ => {}
        }
    }
    xf.eval(t, r, s)
}

fn geom_mat(node: &FbxNode) -> Mat4 {
    let p = node.props70();
    let t = node.prop_vec3(&p, "GeometricTranslation", [0.0; 3]);
    let r = node.prop_vec3(&p, "GeometricRotation", [0.0; 3]);
    let s = node.prop_vec3(&p, "GeometricScaling", [1.0; 3]);
    Mat4::from_translation(Vec3::new(t[0] as f32, t[1] as f32, t[2] as f32)) * euler_mat(r, 0) * Mat4::from_scale(Vec3::new(s[0] as f32, s[1] as f32, s[2] as f32))
}

/// Cross product of two signed axes, as (axis, sign).
fn cross_axis(a: (usize, f32), b: (usize, f32)) -> (usize, f32) {
    let mut va = [0.0f32; 3];
    va[a.0] = a.1;
    let mut vb = [0.0f32; 3];
    vb[b.0] = b.1;
    let c = [va[1] * vb[2] - va[2] * vb[1], va[2] * vb[0] - va[0] * vb[2], va[0] * vb[1] - va[1] * vb[0]];
    let i = c.iter().position(|&x| x != 0.0).unwrap_or(2);
    (i, c[i])
}

/// File axes to Y-up (like ufbx's axis matrix), plus the unit scale.
/// Returns the root matrix; a negative determinant means a mirrored file.
fn root_matrix(node: &FbxNode) -> Mat4 {
    let p = node.props70();
    let get = |k: &str, sk: &str| -> Option<(usize, f32)> {
        let a = node.prop_i64(&p, k, -1);
        if !(0..3).contains(&a) {
            return None;
        }
        Some((a as usize, if node.prop_i64(&p, sk, 1) > 0 { 1.0 } else { -1.0 }))
    };
    let right = get("CoordAxis", "CoordAxisSign").unwrap_or((0, 1.0));
    let up = get("UpAxis", "UpAxisSign").unwrap_or((1, 1.0));
    // A file that only says which way is up still gets a right-handed basis.
    let front = get("FrontAxis", "FrontAxisSign").unwrap_or_else(|| cross_axis(right, up));
    let mut m = Mat4::ZERO;
    if right.0 != up.0 && right.0 != front.0 && up.0 != front.0 {
        m.col_mut(right.0)[0] = right.1;
        m.col_mut(up.0)[1] = up.1;
        m.col_mut(front.0)[2] = front.1;
    } else {
        m = Mat4::IDENTITY;
    }
    m.w_axis.w = 1.0;
    let unit = node.prop_f64(&p, "UnitScaleFactor", 1.0).max(1e-9) * 0.01;
    m * Mat4::from_scale(Vec3::splat(unit as f32))
}

fn child_f64s(node: &FbxNode, key: &str) -> Option<Vec<f64>> {
    node.child(key)?.props.first()?.as_f64s()
}

fn child_f64s_cow<'a>(node: &'a FbxNode, key: &str) -> Option<std::borrow::Cow<'a, [f64]>> {
    node.child(key)?.props.first()?.as_f64s_cow()
}

fn child_i64s(node: &FbxNode, key: &str) -> Option<Vec<i64>> {
    node.child(key)?.props.first()?.as_i64s()
}

fn child_str<'a>(node: &'a FbxNode, key: &str) -> Option<&'a str> {
    node.child(key)?.props.first()?.as_str()
}

// ---------------------------------------------------------------- geometry

/// One stored corner: control point + position in polygon order.
#[derive(Clone, Copy)]
struct Corner {
    cp: u32,
    kth: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum MapType {
    ByPolyVertex,
    ByControlPoint,
    ByPolygon,
    AllSame,
}

fn map_type(s: Option<&str>) -> Option<MapType> {
    match s {
        Some("ByPolygonVertex") => Some(MapType::ByPolyVertex),
        Some("ByControlPoint") => Some(MapType::ByControlPoint),
        Some("ByPolygon") => Some(MapType::ByPolygon),
        Some("AllSame") => Some(MapType::AllSame),
        _ => None,
    }
}

fn has_3_distinct(poly: &[Corner], scratch: &mut Vec<u32>) -> bool {
    match poly.len() {
        0..=2 => false,
        3 => {
            let (a, b, c) = (poly[0].cp, poly[1].cp, poly[2].cp);
            a != b && b != c && a != c
        }
        4 => {
            let (a, b, c, d) = (poly[0].cp, poly[1].cp, poly[2].cp, poly[3].cp);
            let mut n = 1u8;
            if b != a { n += 1; }
            if c != a && c != b { n += 1; }
            if d != a && d != b && d != c { n += 1; }
            n >= 3
        }
        _ => {
            scratch.clear();
            scratch.extend(poly.iter().map(|c| c.cp));
            scratch.sort_unstable();
            scratch.dedup();
            scratch.len() >= 3
        }
    }
}

fn build_geom(node: &FbxNode) -> Option<Geom> {
    let v = child_f64s_cow(node, "Vertices")?;
    if v.is_empty() || !v.len().is_multiple_of(3) {
        return None;
    }
    let nv = v.len() / 3;
    let mut verts = Vec::with_capacity(nv);
    for p in v.as_chunks::<3>().0 {
        verts.push(Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32));
    }
    let pvi_prop = node.child("PolygonVertexIndex")?.props.first()?;
    let pvi_len = pvi_prop.numeric_len()?;
    // Polygons stored flat in `corners` + `poly_starts` (degenerate ones dropped
    // after UV/material lookup, so layer positions stay aligned).
    let mut corners: Vec<Corner> = Vec::with_capacity(pvi_len);
    let mut poly_starts: Vec<usize> = Vec::with_capacity(pvi_len / 3 + 1);
    poly_starts.push(0);
    let mut poly_start = 0usize;
    let push_pvi = |kth: usize, i: i64, corners: &mut Vec<Corner>, poly_starts: &mut Vec<usize>, poly_start: &mut usize| {
        if i < 0 {
            let cp = (!i).max(0) as u64;
            if cp < nv as u64 {
                corners.push(Corner { cp: cp as u32, kth });
            }
            if corners.len() > *poly_start {
                *poly_start = corners.len();
                poly_starts.push(*poly_start);
            }
        } else if (i as u64) < nv as u64 {
            corners.push(Corner { cp: i as u32, kth });
        }
    };
    match pvi_prop {
        Prop::I32A(a) => {
            for (kth, &i) in a.iter().enumerate() {
                push_pvi(kth, i as i64, &mut corners, &mut poly_starts, &mut poly_start);
            }
        }
        Prop::I64A(a) => {
            for (kth, &i) in a.iter().enumerate() {
                push_pvi(kth, i, &mut corners, &mut poly_starts, &mut poly_start);
            }
        }
        _ => {
            let pvi = pvi_prop.as_i64s()?;
            for (kth, &i) in pvi.iter().enumerate() {
                push_pvi(kth, i, &mut corners, &mut poly_starts, &mut poly_start);
            }
        }
    }
    let npolys = poly_starts.len() - 1;
    if npolys == 0 {
        return None;
    }
    let mut keep = Vec::with_capacity(npolys);
    let mut kept = 0usize;
    let mut scratch = Vec::new();
    for pi in 0..npolys {
        let poly = &corners[poly_starts[pi]..poly_starts[pi + 1]];
        let ok = has_3_distinct(poly, &mut scratch);
        if ok {
            kept += 1;
        }
        keep.push(ok);
    }
    if kept == 0 {
        return None;
    }
    let smooth = has_normals(node, nv, pvi_len, npolys);
    let uvs = resolve_uvs(node, nv, &corners, &poly_starts, &keep);
    let slots = mat_slots(node, npolys);
    let mut polys = Vec::with_capacity(kept);
    let mut mat_of_poly = Vec::with_capacity(kept);
    for pi in 0..npolys {
        if !keep[pi] {
            continue;
        }
        let poly = &corners[poly_starts[pi]..poly_starts[pi + 1]];
        let mut f = Vec::with_capacity(poly.len());
        for c in poly {
            f.push(c.cp);
        }
        polys.push(f);
        mat_of_poly.push(slots.get(pi).copied().unwrap_or(0));
    }
    Some(Geom { verts, polys, mat_of_poly, smooth, uvs, skin: None })
}

fn has_normals(node: &FbxNode, nv: usize, ncorners: usize, npolys: usize) -> bool {
    let Some(layer) = node.children("LayerElementNormal").next() else { return false };
    let Some(map) = map_type(child_str(layer, "MappingInformationType")) else { return false };
    let indexed = child_str(layer, "ReferenceInformationType") == Some("IndexToDirect");
    let Some(val_len) = layer.child("Normals").and_then(|c| c.props.first()).and_then(Prop::numeric_len) else {
        return false;
    };
    let at = |i: i64| i >= 0 && (i as usize) * 3 + 2 < val_len;
    if !indexed {
        return match map {
            MapType::ByPolyVertex => val_len == ncorners * 3,
            MapType::ByControlPoint => val_len == nv * 3,
            MapType::ByPolygon => val_len == npolys * 3,
            MapType::AllSame => val_len >= 3,
        };
    }
    let Some(idx_prop) = layer.child("NormalIndex").and_then(|c| c.props.first()) else { return false };
    let Some(idx_len) = idx_prop.numeric_len() else { return false };
    if idx_len == 0 {
        return false;
    }
    let expected = match map {
        MapType::ByPolyVertex => ncorners,
        MapType::ByControlPoint => nv,
        MapType::ByPolygon => npolys,
        MapType::AllSame => return val_len >= 3,
    };
    if idx_len != expected {
        return false;
    }
    match idx_prop {
        Prop::I32A(a) => a.iter().all(|&i| at(i as i64)),
        Prop::I64A(a) => a.iter().all(|&i| at(i)),
        _ => idx_prop.as_i64s().is_some_and(|v| v.iter().all(|&i| at(i))),
    }
}

fn resolve_uvs(node: &FbxNode, nv: usize, corners: &[Corner], poly_starts: &[usize], keep: &[bool]) -> Option<Vec<[f32; 2]>> {
    let layer = node.children("LayerElementUV").next()?;
    let map = map_type(child_str(layer, "MappingInformationType"))?;
    let indexed = child_str(layer, "ReferenceInformationType") == Some("IndexToDirect");
    let vals = child_f64s_cow(layer, "UV")?;
    let idx_prop = if indexed { layer.child("UVIndex").and_then(|c| c.props.first()) } else { None };
    let idx_i32 = match idx_prop {
        Some(Prop::I32A(a)) => Some(a.as_slice()),
        _ => None,
    };
    let idx_owned: Option<std::borrow::Cow<'_, [i64]>> = if indexed && idx_i32.is_none() {
        Some(idx_prop?.as_i64s_cow()?)
    } else {
        None
    };
    let idx_len = if let Some(a) = idx_i32 {
        a.len()
    } else if let Some(ref a) = idx_owned {
        a.len()
    } else {
        0
    };
    if indexed && idx_len == 0 {
        return None;
    }
    let npolys = poly_starts.len() - 1;
    let total_corners = *poly_starts.last().unwrap_or(&0);
    // Validate counts first so a short layer cannot shift the rest.
    let ok = match map {
        MapType::ByPolyVertex if !indexed => vals.len() / 2 >= total_corners,
        MapType::ByPolyVertex => idx_len >= total_corners,
        MapType::ByControlPoint if !indexed => vals.len() / 2 >= nv,
        MapType::ByControlPoint => idx_len >= nv,
        MapType::ByPolygon if !indexed => vals.len() / 2 >= npolys,
        MapType::ByPolygon => idx_len >= npolys,
        MapType::AllSame => vals.len() >= 2,
    };
    if !ok {
        return None;
    }
    let get = |i: usize| -> Option<[f32; 2]> {
        let j = if !indexed {
            i
        } else if let Some(a) = idx_i32 {
            usize::try_from(*a.get(i)?).ok()?
        } else {
            usize::try_from(*idx_owned.as_deref()?.get(i)?).ok()?
        };
        let (u, v) = (*vals.get(j * 2)?, *vals.get(j * 2 + 1)?);
        Some([u as f32, v as f32])
    };
    let mut out = Vec::with_capacity(total_corners);
    for pi in 0..npolys {
        if !keep[pi] {
            continue;
        }
        for c in &corners[poly_starts[pi]..poly_starts[pi + 1]] {
            let i = match map {
                MapType::ByPolyVertex => c.kth,
                MapType::ByControlPoint => c.cp as usize,
                MapType::ByPolygon => pi,
                MapType::AllSame => 0,
            };
            out.push(get(i)?);
        }
    }
    Some(out)
}

fn mat_slots(node: &FbxNode, npolys: usize) -> Vec<usize> {
    let Some(layer) = node.children("LayerElementMaterial").next() else { return vec![0usize; npolys] };
    let map_type = child_str(layer, "MappingInformationType");
    let Some(prop) = layer.child("Materials").and_then(|c| c.props.first()) else { return vec![0usize; npolys] };
    if map_type == Some("AllSame") {
        let idx = match prop {
            Prop::I32A(m) => m.first().copied().unwrap_or(0).max(0) as usize,
            Prop::I64A(m) => m.first().copied().unwrap_or(0).max(0) as usize,
            _ => prop.as_i64s().and_then(|m| m.first().copied()).unwrap_or(0).max(0) as usize,
        };
        return vec![idx; npolys];
    }
    if map_type != Some("ByPolygon") {
        return vec![0usize; npolys];
    }
    match prop {
        Prop::I32A(m) if m.len() >= npolys => m.iter().take(npolys).map(|&x| x.max(0) as usize).collect(),
        Prop::I64A(m) if m.len() >= npolys => m.iter().take(npolys).map(|&x| x.max(0) as usize).collect(),
        _ => match prop.as_i64s() {
            Some(m) if m.len() >= npolys => m.iter().take(npolys).map(|&x| x.max(0) as usize).collect(),
            _ => vec![0usize; npolys],
        },
    }
}

// ---------------------------------------------------------------- materials & textures

fn build_mat(node: &FbxNode, name: &str) -> FbxMat {
    let p = node.props70();
    let diffuse = node.prop_vec3(&p, "Diffuse", [f64::NAN, 0.0, 0.0]);
    let diffuse = if diffuse[0].is_nan() {
        if p.contains_key("DiffuseColor") { Some(node.prop_vec3(&p, "DiffuseColor", [1.0; 3])) } else { None }
    } else {
        Some(diffuse)
    };
    let mut opacity = 1.0 - node.prop_f64(&p, "TransparencyFactor", 0.0);
    if opacity <= 0.001 {
        opacity = 1.0; // many exporters write 0 by mistake
    }
    let color = diffuse.map(|d| {
        let f = node.prop_f64(&p, "DiffuseFactor", 1.0) as f32;
        [(d[0] as f32) * f, (d[1] as f32) * f, (d[2] as f32) * f, opacity as f32]
    });
    let e = node.prop_vec3(&p, "Emissive", [f64::NAN, 0.0, 0.0]);
    let e = if e[0].is_nan() { node.prop_vec3(&p, "EmissiveColor", [0.0; 3]) } else { e };
    let ef = node.prop_f64(&p, "EmissiveFactor", 1.0) as f32;
    let metallic = if p.contains_key("ReflectionFactor") {
        (node.prop_f64(&p, "ReflectionFactor", 0.0) as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let roughness = if p.contains_key("Shininess") {
        let shin = node.prop_f64(&p, "Shininess", 16.0);
        (1.0 - (shin / 100.0).clamp(0.0, 1.0).sqrt()) as f32
    } else {
        0.6
    };
    FbxMat {
        name: if name.is_empty() { "Material".into() } else { name.to_string() },
        color,
        emission: [(e[0] as f32) * ef, (e[1] as f32) * ef, (e[2] as f32) * ef],
        metallic,
        roughness,
        texture: None,
    }
}

fn fbx_mat_to_material(fm: &FbxMat, textures: &[FbxTexture]) -> crate::scene::Material {
    let mut mat = crate::scene::Material {
        base_color: fm.color.unwrap_or_else(|| crate::scene::Material::default().base_color),
        metallic: fm.metallic,
        roughness: fm.roughness,
        emission: fm.emission[0].max(fm.emission[1]).max(fm.emission[2]),
        ..Default::default()
    };
    if let Some(ti) = fm.texture {
        if let Some(tex) = textures.get(ti) {
            let hint = if !tex.rel.is_empty() {
                tex.rel.as_str()
            } else if !tex.file.is_empty() {
                tex.file.as_str()
            } else {
                tex.name.as_str()
            };
            if let Some(bytes) = &tex.data {
                let mut slot = crate::texture::TextureSlot::from_path(hint.to_string());
                slot.embed_force(bytes, crate::texture::mime_for_path(hint));
                mat.base_tex = slot;
            } else if !hint.is_empty() {
                mat.base_tex = crate::texture::TextureSlot::from_path(hint.to_string());
            }
        }
    }
    mat
}

/// The image a texture names: the path as written, next to the model, or
/// anywhere below the model's folder with the same name.
pub(crate) fn find_image_bytes(dir: Option<&Path>, file: &str, rel: &str) -> Option<Vec<u8>> {
    let mut tries = Vec::new();
    if !file.is_empty() {
        tries.push(std::path::PathBuf::from(file));
    }
    if !rel.is_empty() {
        if let Some(d) = dir {
            tries.push(d.join(rel));
        }
    }
    let mut base = file.rsplit(['/', '\\']).next().unwrap_or("");
    if base.is_empty() {
        base = rel.rsplit(['/', '\\']).next().unwrap_or("");
    }
    if !base.is_empty() {
        if let Some(d) = dir {
            tries.push(d.join(base));
        }
    }
    for t in &tries {
        if let Ok(b) = std::fs::read(t) {
            return Some(b);
        }
    }
    let dir = dir?;
    if base.is_empty() {
        return None;
    }
    // By name, ignoring case and the extension.
    let lower = base.to_lowercase();
    let stem = std::path::Path::new(&lower).file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string();
    for f in super::files_below(dir, 2000) {
        let n = f.file_name().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
        if n != lower && std::path::Path::new(&n).file_stem().and_then(|s| s.to_str()).unwrap_or("") != stem {
            continue;
        }
        if let Ok(b) = std::fs::read(&f) {
            return Some(b);
        }
    }
    None
}

// ---------------------------------------------------------------- skin & animation

fn mat16(vals: &[f64]) -> Mat4 {
    if vals.len() < 16 {
        return Mat4::IDENTITY;
    }
    Mat4::from_cols_slice(&vals.iter().take(16).map(|&v| v as f32).collect::<Vec<_>>())
}

#[allow(clippy::too_many_arguments)]
fn build_skin(
    geom_id: i64,
    objs: &[ObjInfo],
    by_id: &HashMap<i64, usize>,
    objects: &FbxNode,
    children_of: &HashMap<i64, Vec<(i64, Option<String>)>>,
    parents_of: &HashMap<i64, Vec<(i64, Option<String>)>>,
    model_of: &HashMap<i64, usize>,
) -> Option<Skin> {
    let linked = |id: i64| children_of.get(&id).into_iter().flatten().chain(parents_of.get(&id).into_iter().flatten());
    let mut clusters = Vec::new();
    for (other, _) in linked(geom_id) {
        let Some(o) = by_id.get(other).map(|&i| &objs[i]) else { continue };
        if o.class != "Deformer" || o.subtype != "Skin" {
            continue;
        }
        for (cl, _) in linked(o.id) {
            if clusters.len() >= 16384 {
                break;
            }
            let Some(c) = by_id.get(cl).map(|&i| &objs[i]) else { continue };
            if c.class != "Deformer" || c.subtype != "Cluster" {
                continue;
            }
            let n = &objects.children[c.node];
            let mut indexes: Vec<i32> = child_i64s(n, "Indexes").unwrap_or_default().iter().map(|&x| x as i32).collect();
            let mut weights: Vec<f32> = child_f64s(n, "Weights").unwrap_or_default().iter().map(|&x| x as f32).collect();
            let len = indexes.len().min(weights.len());
            indexes.truncate(len);
            weights.truncate(len);
            let t = mat16(&child_f64s(n, "Transform").unwrap_or_default());
            let tl_vals = child_f64s(n, "TransformLink").unwrap_or_default();
            let link = (tl_vals.len() >= 16).then(|| mat16(&tl_vals)).filter(|m| m.is_finite() && m.determinant().abs() > 1e-12);
            let tl = mat16(&tl_vals);
            let mut bone = None;
            for (b, _) in linked(c.id) {
                if let Some(&mi) = model_of.get(b) {
                    bone = Some(mi);
                    break;
                }
            }
            clusters.push(Cluster { bone, indexes, weights, mesh_to_bone: tl.inverse() * t, link });
        }
    }
    if clusters.is_empty() { None } else { Some(Skin { clusters }) }
}

struct Scene {
    objs: Vec<ObjInfo>,
    by_id: HashMap<i64, usize>,
    children_of: HashMap<i64, Vec<(i64, Option<String>)>>,
    parents_of: HashMap<i64, Vec<(i64, Option<String>)>>,
    models: Vec<Model>,
    model_of: HashMap<i64, usize>,
    geoms: Vec<Geom>,
    geom_of: HashMap<i64, usize>,
    mats: Vec<FbxMat>,
    mat_of: HashMap<i64, usize>,
    #[allow(dead_code)] // TODO(#3): textures resolve into materials.
    textures: Vec<FbxTexture>,
    tex_of: HashMap<i64, usize>,
    anims: Vec<FbxAnim>,
    root: Mat4,
}

fn convert(doc: &FbxNode, dir: Option<&Path>, name: &str) -> Result<Vec<Imported>, String> {
    let scene = build_scene(doc, dir)?;
    scene_to_imported(&scene, name)
}

fn build_scene(doc: &FbxNode, dir: Option<&Path>) -> Result<Scene, String> {
    let objects = doc.child("Objects").ok_or_else(|| "FBX file has no objects".to_string())?;
    let mut objs = Vec::new();
    let mut by_id = HashMap::new();
    for (i, n) in objects.children.iter().enumerate() {
        let Some(id) = n.prop(0).and_then(|p| p.as_i64()) else { continue };
        if by_id.contains_key(&id) {
            continue;
        }
        let attr = n.prop(1).and_then(|p| p.as_str()).unwrap_or("");
        let subtype = n.prop(2).and_then(|p| p.as_str()).unwrap_or("");
        by_id.insert(id, objs.len());
        objs.push(ObjInfo { id, name: clean_name(attr), class: n.name.clone(), subtype: subtype.to_string(), node: i });
    }
    let mut children_of: HashMap<i64, Vec<(i64, Option<String>)>> = HashMap::new();
    let mut parents_of: HashMap<i64, Vec<(i64, Option<String>)>> = HashMap::new();
    if let Some(conns) = doc.child("Connections") {
        for c in conns.children("C") {
            let op = c.prop(0).and_then(|p| p.as_str()).unwrap_or("") == "OP";
            let (Some(src), Some(dst)) = (c.prop(1).and_then(|p| p.as_i64()), c.prop(2).and_then(|p| p.as_i64())) else { continue };
            let prop = if op { c.prop(3).and_then(|p| p.as_str()).map(|s| s.to_string()) } else { None };
            children_of.entry(dst).or_default().push((src, prop.clone()));
            parents_of.entry(src).or_default().push((dst, prop));
        }
    }
    let root = doc.child("GlobalSettings").map(root_matrix).unwrap_or_else(|| Mat4::from_scale(Vec3::splat(0.01)));
    let mut scene = Scene {
        objs,
        by_id,
        children_of,
        parents_of,
        models: Vec::new(),
        model_of: HashMap::new(),
        geoms: Vec::new(),
        geom_of: HashMap::new(),
        mats: Vec::new(),
        mat_of: HashMap::new(),
        textures: Vec::new(),
        tex_of: HashMap::new(),
        anims: Vec::new(),
        root,
    };
    let onode = |o: &ObjInfo| &objects.children[o.node];
    for o in &scene.objs {
        if o.class != "Model" {
            continue;
        }
        let n = onode(o);
        scene.model_of.insert(o.id, scene.models.len());
        scene.models.push(Model {
            source: n.clone(),
            name: o.name.clone(),
            parent: None,
            geom: None,
            local: node_local(n),
            geom_mat: geom_mat(n),
            mats: Vec::new(),
            is_bone: o.subtype == "LimbNode",
        });
    }
    for o in &scene.objs {
        if o.class != "Geometry" {
            continue;
        }
        if let Some(g) = build_geom(onode(o)) {
            scene.geom_of.insert(o.id, scene.geoms.len());
            scene.geoms.push(g);
        }
    }
    for o in &scene.objs {
        if o.class != "Material" {
            continue;
        }
        scene.mat_of.insert(o.id, scene.mats.len());
        scene.mats.push(build_mat(onode(o), &o.name));
    }
    for o in &scene.objs {
        if o.class != "Texture" {
            continue;
        }
        let n = onode(o);
        let p = n.props70();
        let s = |k: &str| p.get(k).and_then(|v| v.first()).and_then(|x| x.as_str()).unwrap_or("").to_string();
        let (mut file, mut rel) = (s("FileName"), s("RelativeFilename"));
        // Embedded content lives on the linked video.
        let mut data = None;
        let linked = scene.children_of.get(&o.id).into_iter().flatten().chain(scene.parents_of.get(&o.id).into_iter().flatten());
        for (v, _) in linked {
            let Some(v) = scene.by_id.get(v).map(|&i| &scene.objs[i]) else { continue };
            if v.class != "Video" {
                continue;
            }
            let vn = onode(v);
            if let Some(c) = vn.child("Content").and_then(|c| c.props.first()) {
                data = match c {
                    Prop::Raw(b) => Some(b.clone()),
                    Prop::Str(st) => Some(st.as_bytes().to_vec()),
                    _ => None,
                };
            }
            if data.is_some() {
                break;
            }
            let vp = vn.props70();
            if file.is_empty() {
                file = vp.get("FileName").and_then(|vv| vv.first()).and_then(|x| x.as_str()).unwrap_or("").to_string();
            }
            if rel.is_empty() {
                rel = vp.get("RelativeFilename").and_then(|vv| vv.first()).and_then(|x| x.as_str()).unwrap_or("").to_string();
            }
        }
        if data.is_none() {
            data = find_image_bytes(dir, &file, &rel);
        }
        scene.tex_of.insert(o.id, scene.textures.len());
        scene.textures.push(FbxTexture { name: o.name.clone(), file, rel, data });
    }
    // Material -> texture links (a diffuse map first).
    for o in &scene.objs {
        let Some(&mi) = scene.mat_of.get(&o.id) else { continue };
        if let Some(cs) = scene.children_of.get(&o.id) {
            let mut best = None;
            for (src, prop) in cs {
                let Some(&ti) = scene.tex_of.get(src) else { continue };
                if prop.as_deref().is_some_and(|p| p == "DiffuseColor" || p == "Diffuse") {
                    best = Some(ti);
                    break;
                }
                if best.is_none() {
                    best = Some(ti);
                }
            }
            scene.mats[mi].texture = best;
        }
    }
    // Models, second pass: parents, geometry, materials.
    for o in &scene.objs {
        let Some(&mi) = scene.model_of.get(&o.id) else { continue };
        if let Some(ps) = scene.parents_of.get(&o.id) {
            for (dst, _) in ps {
                if let Some(&pi) = scene.model_of.get(dst) {
                    if pi != mi {
                        scene.models[mi].parent = Some(pi);
                        break;
                    }
                }
            }
        }
        if let Some(cs) = scene.children_of.get(&o.id) {
            for (src, _) in cs {
                if let Some(&gi) = scene.geom_of.get(src) {
                    scene.models[mi].geom = Some(gi);
                    break;
                }
            }
            for (src, _) in cs {
                if let Some(&ti) = scene.mat_of.get(src) {
                    if !scene.models[mi].mats.contains(&ti) {
                        scene.models[mi].mats.push(ti);
                    }
                }
            }
        }
    }
    // Skins need the finished model links.
    for o in &scene.objs {
        if let Some(&gi) = scene.geom_of.get(&o.id) {
            scene.geoms[gi].skin =
                build_skin(o.id, &scene.objs, &scene.by_id, objects, &scene.children_of, &scene.parents_of, &scene.model_of);
        }
    }
    scene.anims = build_anims(&scene.objs, &scene.by_id, objects, &scene.children_of, &scene.parents_of, &scene.model_of);
    Ok(scene)
}

fn scene_to_imported(scene: &Scene, name: &str) -> Result<Vec<Imported>, String> {
    Ok(scene_to_parts(scene, name)?.into_iter().map(|p| p.imported).collect())
}

/// One imported mesh and where its vertices came from (for skins).
struct Part {
    imported: Imported,
    extra_materials: Vec<crate::scene::Material>,
    model: usize,
    /// Control point (file vertex) of each mesh vertex.
    cps: Vec<u32>,
}

/// World transforms in file space, memoized (cycles fall back to identity links).
fn model_worlds(scene: &Scene) -> Vec<Mat4> {
    let mut worlds: Vec<Option<Mat4>> = vec![None; scene.models.len()];
    for mi in 0..scene.models.len() {
        if worlds[mi].is_some() {
            continue;
        }
        let mut chain = Vec::new();
        let mut cur = mi;
        loop {
            if worlds[cur].is_some() || chain.contains(&cur) {
                break;
            }
            chain.push(cur);
            match scene.models[cur].parent {
                Some(p) if p < scene.models.len() => cur = p,
                _ => break,
            }
        }
        let mut w = if chain.contains(&cur) { Mat4::IDENTITY } else { worlds[cur].unwrap_or(Mat4::IDENTITY) };
        for &m in chain.iter().rev() {
            w *= scene.models[m].local;
            worlds[m] = Some(w);
        }
    }
    worlds.into_iter().map(|w| w.unwrap_or(Mat4::IDENTITY)).collect()
}

fn scene_to_parts(scene: &Scene, name: &str) -> Result<Vec<Part>, String> {
    let worlds = model_worlds(scene);
    let c = y_to_z_matrix();
    let ci = c.inverse();
    let mut out = Vec::new();
    let mut remap: Vec<u32> = Vec::new();
    let mut touched: Vec<u32> = Vec::new();
    for (mi, m) in scene.models.iter().enumerate() {
        let Some(gi) = m.geom else { continue };
        let g = &scene.geoms[gi];
        let w = scene.root * worlds[mi] * m.geom_mat;
        let matrix = c * w * ci;
        // Mirrored instances (negative determinant, as in left-handed
        // files): reverse the faces so they still point out.
        let mirror = w.determinant() < 0.0;
        if remap.len() < g.verts.len() {
            remap.resize(g.verts.len(), u32::MAX);
        }
        let first_slot = g.mat_of_poly.first().copied().unwrap_or(0);
        let all_same = g.mat_of_poly.iter().all(|&s| s == first_slot);
        let buckets: Vec<(usize, Vec<usize>)> = if all_same {
            if g.polys.is_empty() {
                Vec::new()
            } else {
                vec![(first_slot, Vec::new())]
            }
        } else {
            let mut by_slot: std::collections::BTreeMap<usize, Vec<usize>> = std::collections::BTreeMap::new();
            for (pi, &s) in g.mat_of_poly.iter().enumerate() {
                by_slot.entry(s).or_default().push(pi);
            }
            by_slot.into_iter().collect()
        };
        let multi = buckets.len() > 1;
        for (slot, poly_ids) in buckets {
            let est_faces = if all_same { g.polys.len() } else { poly_ids.len() };
            let mut mesh = Mesh {
                verts: Vec::with_capacity(g.verts.len().min(est_faces * 4)),
                faces: Vec::with_capacity(est_faces),
                smooth: g.smooth,
                ..Default::default()
            };
            let mut cps = Vec::with_capacity(mesh.verts.capacity());
            let mut add_poly = |poly: &[u32]| {
                let mut f = Vec::with_capacity(poly.len());
                for &cp in poly {
                    let slot_r = &mut remap[cp as usize];
                    let li = if *slot_r != u32::MAX {
                        *slot_r
                    } else {
                        let id = mesh.verts.len() as u32;
                        mesh.verts.push(super::y_up_to_z_up(g.verts[cp as usize]));
                        cps.push(cp);
                        *slot_r = id;
                        touched.push(cp);
                        id
                    };
                    f.push(li);
                }
                if mirror {
                    f.reverse();
                }
                mesh.faces.push(f);
            };
            if all_same {
                for poly in &g.polys {
                    add_poly(poly);
                }
            } else {
                for pi in poly_ids {
                    add_poly(&g.polys[pi]);
                }
            }
            for &cp in &touched {
                remap[cp as usize] = u32::MAX;
            }
            touched.clear();
            if mesh.faces.is_empty() {
                continue;
            }
            let ti = m.mats.get(slot).copied();
            let color = ti.and_then(|t| scene.mats[t].color);
            let obj_name = if multi {
                format!("{} [{}]", m.name, ti.map(|t| scene.mats[t].name.as_str()).unwrap_or("?"))
            } else if m.name.is_empty() {
                name.to_string()
            } else {
                m.name.clone()
            };
            out.push(Part { imported: Imported { name: obj_name, mesh, matrix, color, material: None }, extra_materials: Vec::new(), model: mi, cps });
        }
    }
    if out.is_empty() {
        return Err("the FBX file has no meshes".into());
    }
    Ok(out)
}

/// Like [`scene_to_parts`], but keeps each FBX mesh model as a single mesh
/// with per-polygon `face_materials` and `extra_materials` (preserving all
/// material slots on one object instead of splitting by material).
fn scene_to_merged_parts(scene: &Scene, name: &str) -> Result<Vec<Part>, String> {
    let worlds = model_worlds(scene);
    let c = y_to_z_matrix();
    let ci = c.inverse();
    let mut out = Vec::new();
    let mut remap: Vec<u32> = Vec::new();
    let mut touched: Vec<u32> = Vec::new();
    for (mi, m) in scene.models.iter().enumerate() {
        let Some(gi) = m.geom else { continue };
        let g = &scene.geoms[gi];
        if g.polys.is_empty() {
            continue;
        }
        let w = scene.root * worlds[mi] * m.geom_mat;
        let matrix = c * w * ci;
        let mirror = w.determinant() < 0.0;
        if remap.len() < g.verts.len() {
            remap.resize(g.verts.len(), u32::MAX);
        }

        let total_corners: usize = g.polys.iter().map(Vec::len).sum();
        let has_uvs = g.uvs.as_ref().is_some_and(|u| u.len() == total_corners);
        let mut mesh = Mesh {
            verts: Vec::with_capacity(g.verts.len().min(g.polys.len() * 4)),
            faces: Vec::with_capacity(g.polys.len()),
            uvs: if has_uvs { Vec::with_capacity(g.polys.len()) } else { Vec::new() },
            smooth: g.smooth,
            ..Default::default()
        };
        let mut cps = Vec::with_capacity(mesh.verts.capacity());

        // Collect used raw material slots in ascending order so FBX slot 0 stays slot 0.
        let mut used_slots: std::collections::BTreeSet<usize> = std::collections::BTreeSet::new();
        for pi in 0..g.polys.len() {
            used_slots.insert(g.mat_of_poly.get(pi).copied().unwrap_or(0));
        }
        let ordered_slots: Vec<usize> = used_slots.into_iter().collect();
        let slot_remap: HashMap<usize, u16> = ordered_slots
            .iter()
            .enumerate()
            .map(|(local, &raw)| (raw, local.min(u16::MAX as usize) as u16))
            .collect();
        let multi_mat = ordered_slots.len() > 1;
        if multi_mat {
            mesh.face_materials.reserve(g.polys.len());
        }

        let mut uv_cursor = 0usize;
        for (pi, poly) in g.polys.iter().enumerate() {
            let mut f = Vec::with_capacity(poly.len());
            for &cp in poly {
                let slot_r = &mut remap[cp as usize];
                let li = if *slot_r != u32::MAX {
                    *slot_r
                } else {
                    let id = mesh.verts.len() as u32;
                    mesh.verts.push(super::y_up_to_z_up(g.verts[cp as usize]));
                    cps.push(cp);
                    *slot_r = id;
                    touched.push(cp);
                    id
                };
                f.push(li);
            }
            if has_uvs {
                let raw_uv = g.uvs.as_deref().unwrap();
                let mut fuv: Vec<glam::Vec2> = raw_uv[uv_cursor..uv_cursor + poly.len()]
                    .iter()
                    .map(|u| glam::Vec2::new(u[0], u[1]))
                    .collect();
                uv_cursor += poly.len();
                if mirror {
                    fuv.reverse();
                }
                mesh.uvs.push(fuv);
            }
            if mirror {
                f.reverse();
            }
            mesh.faces.push(f);
            if multi_mat {
                let raw_slot = g.mat_of_poly.get(pi).copied().unwrap_or(0);
                mesh.face_materials.push(slot_remap.get(&raw_slot).copied().unwrap_or(0));
            }
        }
        for &cp in &touched {
            remap[cp as usize] = u32::MAX;
        }
        touched.clear();
        if mesh.faces.is_empty() {
            continue;
        }
        if multi_mat {
            mesh.compact_face_materials();
        }

        let mut slot_iter = ordered_slots.into_iter();
        let (color, material) = match slot_iter.next().and_then(|s| m.mats.get(s).copied()) {
            Some(ti) => (scene.mats[ti].color, Some(fbx_mat_to_material(&scene.mats[ti], &scene.textures))),
            None => (None, None),
        };
        let extra_materials: Vec<crate::scene::Material> = slot_iter
            .map(|s| match m.mats.get(s).copied() {
                Some(ti) => fbx_mat_to_material(&scene.mats[ti], &scene.textures),
                None => crate::scene::Material::default(),
            })
            .collect();
        let obj_name = if m.name.is_empty() { name.to_string() } else { m.name.clone() };
        out.push(Part {
            imported: Imported { name: obj_name, mesh, matrix, color, material },
            extra_materials,
            model: mi,
            cps,
        });
    }
    if out.is_empty() {
        return Err("the FBX file has no meshes".into());
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn build_anims(
    objs: &[ObjInfo],
    by_id: &HashMap<i64, usize>,
    objects: &FbxNode,
    children_of: &HashMap<i64, Vec<(i64, Option<String>)>>,
    parents_of: &HashMap<i64, Vec<(i64, Option<String>)>>,
    model_of: &HashMap<i64, usize>,
) -> Vec<FbxAnim> {
    let linked = |id: i64| children_of.get(&id).into_iter().flatten().chain(parents_of.get(&id).into_iter().flatten());
    let is = |id: i64, class: &str| by_id.get(&id).is_some_and(|&i| objs[i].class == class);
    let mut anims = Vec::new();
    for o in objs {
        if o.class != "AnimStack" {
            continue;
        }
        let mut anim = FbxAnim { name: o.name.clone(), begin: f64::MAX, end: f64::MIN, curves: Vec::new() };
        for (layer, _) in linked(o.id).filter(|(id, _)| is(*id, "AnimLayer")) {
            for (cn, _) in linked(*layer).filter(|(id, _)| is(*id, "AnimCurveNode")) {
                // Target: model + property over an OP connection.
                let mut target = None;
                for (m, prop) in linked(*cn) {
                    if !model_of.contains_key(m) {
                        continue;
                    }
                    if let Some(p) = prop {
                        if ["Lcl Translation", "Lcl Rotation", "Lcl Scaling"].contains(&p.as_str()) {
                            target = Some((model_of[m], p.clone()));
                            break;
                        }
                    }
                }
                let Some((mi, property)) = target else { continue };
                for (cu, prop) in linked(*cn) {
                    if !is(*cu, "AnimCurve") {
                        continue;
                    }
                    let channel = match prop.as_deref() {
                        Some("d|X") => 0,
                        Some("d|Y") => 1,
                        Some("d|Z") => 2,
                        _ => continue,
                    };
                    let Some(cu) = by_id.get(cu).map(|&i| &objects.children[objs[i].node]) else { continue };
                    let times = child_i64s(cu, "KeyTime").unwrap_or_default();
                    let values = child_f64s(cu, "KeyValueFloat").unwrap_or_default();
                    let mut keys: Vec<(f64, f32)> =
                        times.iter().zip(&values).take(4_000_000).map(|(&t, &v)| (fbx_time(t), v as f32)).collect();
                    if keys.is_empty() {
                        continue;
                    }
                    for (t, _) in &keys {
                        anim.begin = anim.begin.min(*t);
                        anim.end = anim.end.max(*t);
                    }
                    anim.curves.push(AnimCurve { model: mi, property: property.clone(), channel, keys: std::mem::take(&mut keys) });
                }
            }
        }
        if anim.begin > anim.end {
            anim.begin = 0.0;
            anim.end = 0.0;
        }
        anims.push(anim);
    }
    anims
}

// ---------------------------------------------------------------- rig (issue #1)

/// Meshes plus the skeleton: LimbNode models (and any model a skin cluster
/// links to) become one armature; cluster weights become skin columns.
pub fn read_rigged(bytes: &[u8], dir: Option<&Path>, name: &str) -> Result<ImportedScene, String> {
    let scene = build_scene(&parse_doc(bytes)?, dir)?;
    let parts = scene_to_parts(&scene, name)?;
    let rigs = fbx_rig(&scene, &parts, name).into_iter().collect();
    Ok(ImportedScene { meshes: parts.into_iter().map(|p| p.imported).collect(), rigs, ..Default::default() })
}

/// Read an FBX file into `ImportNode`s where multi-material models stay single
/// objects with `Mesh::face_materials` and `extra_materials` populated.
pub fn read_nodes(bytes: &[u8], dir: Option<&Path>, name: &str) -> Result<Vec<super::ImportNode>, String> {
    let scene = build_scene(&parse_doc(bytes)?, dir)?;
    let parts = scene_to_merged_parts(&scene, name)?;
    Ok(parts
        .into_iter()
        .map(|p| super::ImportNode {
            name: p.imported.name,
            kind: super::ImportKind::Mesh {
                mesh: p.imported.mesh,
                color: p.imported.color,
                material: p.imported.material,
                extra_materials: p.extra_materials,
            },
            parent: None,
            matrix: p.imported.matrix,
            action: Default::default(),
        })
        .collect())
}

/// Additive animation import; existing flat and rigged readers stay available.
/// Takes use the parser's pivot/pre/post/rotation-order and unit conversion.
pub fn read_exchange(bytes: &[u8], dir: Option<&Path>, name: &str, tm: super::AnimTiming) -> Result<super::ExchangeScene, String> {
    use crate::scene::{Object, ObjKind};
    use crate::mesh::MeshRef;
    if !tm.fps.is_finite() || tm.fps <= 0. { return Err("invalid animation timing".into()); }
    let mut scene = build_scene(&parse_doc(bytes)?, dir)?;
    let parts = scene_to_merged_parts(&scene, name)?;
    let c = y_to_z_matrix();
    let ci = c.inverse();
    let mut objects = Vec::new();
    for model in &scene.models {
        let mut object = Object::new(0, &model.name, ObjKind::Empty);
        object.import_helper = true;
        object.parent = model.parent.map(|p| p as crate::scene::ObjId);
        object.set_local_matrix(c * if model.parent.is_none() { scene.root * model.local } else { model.local } * ci);
        objects.push(object);
    }
    let rig = fbx_rig(&scene, &parts, name);
    let mut mesh_indices = Vec::with_capacity(parts.len());
    for part in parts {
        let mut object = Object::new(0, &part.imported.name, ObjKind::Mesh(MeshRef::new(part.imported.mesh)));
        object.parent = Some(part.model as crate::scene::ObjId);
        object.set_local_matrix(c * scene.models[part.model].geom_mat * ci);
        if let Some(mat) = part.imported.material {
            object.material = mat;
        } else if let Some(color) = part.imported.color {
            object.material.base_color = color;
        }
        object.extra_materials = part.extra_materials;
        mesh_indices.push(objects.len());
        objects.push(object);
    }
    let arm_index = objects.len();
    if let Some(rig) = rig {
        for (mesh, weights) in rig.skins {
            objects[mesh_indices[mesh]].skin = Some(crate::rig::Skin { armature: arm_index as crate::scene::ObjId, weights: weights.into(), inverse_bind: Vec::new() });
        }
        // Rigid pieces under a bone (no weights) ride on the armature bone:
        // under the helper node they stayed behind when the bone was posed.
        let world = |objects: &[Object], mut i: usize| -> Mat4 {
            let mut m = Mat4::IDENTITY;
            for _ in 0..256 {
                m = objects[i].local_matrix() * m;
                match objects[i].parent { Some(p) if (p as usize) < objects.len() => i = p as usize, _ => break }
            }
            m
        };
        for &mi in &mesh_indices {
            if objects[mi].skin.is_some() { continue; }
            let mut cur = objects[mi].parent.map(|p| p as usize);
            let mut found = None;
            for _ in 0..256 {
                let Some(p) = cur.filter(|&p| p < scene.models.len()) else { break };
                if scene.models[p].is_bone {
                    if let Some(bi) = rig.armature.find(&scene.models[p].name) {
                        found = Some(bi);
                        break;
                    }
                }
                cur = scene.models[p].parent;
            }
            let Some(bi) = found else { continue };
            let offset = rig.armature.rest_global(bi).inverse() * world(&objects, mi);
            objects[mi].attachments = vec![crate::attachments::AnchorEvent { frame: -1.0e6, target: Some(arm_index as crate::scene::ObjId), bone: Some(rig.armature.bones[bi].name.clone()), offset }];
        }
        objects.push(Object::new(0, rig.name, ObjKind::Armature(rig.armature)));
    }
    let bones: Vec<usize> = scene.models.iter().enumerate().filter(|(i, m)| m.is_bone || scene.geoms.iter().flat_map(|g| g.skin.iter()).flat_map(|s| &s.clusters).any(|cl| cl.bone == Some(*i))).map(|(i, _)| i).collect();
    let xforms: Vec<ModelXform> = scene.models.iter().map(|m| ModelXform::from_node(&m.source)).collect();
    let base_locals: Vec<Mat4> = scene.models.iter().map(|m| m.local).collect();
    let (bone_rest_inv, bone_prefixes): (Vec<Mat4>, Vec<String>) = if let Some(arm) = objects.get(arm_index).and_then(Object::armature) {
        let rgs: Vec<Mat4> = (0..arm.bones.len()).map(|bi| arm.rest_global(bi)).collect();
        let invs = arm
            .bones
            .iter()
            .enumerate()
            .map(|(bi, b)| b.parent.map_or(rgs[bi], |p| rgs[p].inverse() * rgs[bi]).inverse())
            .collect();
        let pref = (0..arm.bones.len()).map(|bi| format!("bone.{bi}.")).collect();
        (invs, pref)
    } else {
        (Vec::new(), Vec::new())
    };
    let mut clips = Vec::with_capacity(scene.anims.len());
    for take in &scene.anims {
        let start = (tm.frame_start + take.begin as f32 * tm.fps).floor() as i64;
        let end = (tm.frame_start + take.end as f32 * tm.fps).ceil() as i64;
        if end.saturating_sub(start) > 100_000 { return Err("FBX take exceeds animation frame limit".into()); }
        type ModelCurve<'a> = (u8, usize, &'a [(f64, f32)]);
        let mut by_model: Vec<Vec<ModelCurve<'_>>> = vec![Vec::new(); scene.models.len()];
        for curve in &take.curves {
            let keys = &curve.keys;
            if keys.iter().any(|(t, v)| !t.is_finite() || !v.is_finite()) || keys.windows(2).any(|w| w[0].0 > w[1].0) {
                return Err("invalid FBX animation keys".into());
            }
            let prop_kind = match curve.property.as_str() {
                "Lcl Translation" => 0,
                "Lcl Rotation" => 1,
                "Lcl Scaling" => 2,
                _ => continue,
            };
            if curve.model < by_model.len() {
                by_model[curve.model].push((prop_kind, curve.channel, keys.as_slice()));
            }
        }
        let mut actions = vec![crate::anim::Action::default(); objects.len()];
        let mut bone_worlds = vec![Mat4::IDENTITY; bones.len()];
        for frame in start..=end {
            let time = (frame as f64 - tm.frame_start as f64) / tm.fps as f64;
            for (mi, model) in scene.models.iter_mut().enumerate() {
                let xf = &xforms[mi];
                let (mut t, mut r, mut s) = (xf.t, xf.r, xf.s);
                for &(prop_kind, axis, keys) in &by_model[mi] {
                    let k = keys.partition_point(|(kt, _)| *kt <= time).saturating_sub(1);
                    let (kt, a) = keys[k];
                    let value = match keys.get(k + 1) {
                        Some(&(tb, b)) if time > kt && tb > kt => a + (b - a) * ((time - kt) / (tb - kt)).clamp(0., 1.) as f32,
                        _ => a,
                    };
                    match prop_kind {
                        0 => t[axis] = value as f64,
                        1 => r[axis] = value as f64,
                        _ => s[axis] = value as f64,
                    }
                }
                model.local = xf.eval(t, r, s);
                let local = c * if model.parent.is_none() { scene.root * model.local } else { model.local } * ci;
                super::insert_transform(&mut actions[mi], "", frame as f32, local);
            }
            if let Some(arm) = objects.get(arm_index).and_then(Object::armature) {
                let worlds = model_worlds(&scene);
                for (bi, &mi) in bones.iter().enumerate() {
                    bone_worlds[bi] = c * scene.root * worlds[mi] * ci;
                }
                for (bi, bone) in arm.bones.iter().enumerate() {
                    let local = bone.parent.map_or(bone_worlds[bi], |p| bone_worlds[p].inverse() * bone_worlds[bi]);
                    super::insert_transform(&mut actions[arm_index], &bone_prefixes[bi], frame as f32, bone_rest_inv[bi] * local);
                }
            }
        }
        clips.push(super::ExchangeClip { name: take.name.clone(), actions: actions.into_iter().enumerate().filter(|(_, a)| !a.is_empty()).collect() });
    }
    for (model, local) in scene.models.iter_mut().zip(base_locals) { model.local = local; }
    Ok(super::ExchangeScene { node_ids: (0..scene.models.len()).collect(), objects, clips })
}

fn fbx_rig(scene: &Scene, parts: &[Part], name: &str) -> Option<ImportedRig> {
    let worlds = model_worlds(scene);
    let c = y_to_z_matrix();
    let mut is_bone: Vec<bool> = scene.models.iter().map(|m| m.is_bone).collect();
    // Bind pose of each bone (file world space), from the clusters.
    let mut bind: HashMap<usize, Mat4> = HashMap::new();
    for g in &scene.geoms {
        for cl in g.skin.iter().flat_map(|s| &s.clusters) {
            if let Some(b) = cl.bone.filter(|&b| b < is_bone.len()) {
                is_bone[b] = true;
                if let Some(l) = cl.link {
                    bind.entry(b).or_insert(l);
                }
            }
        }
    }
    let bones: Vec<usize> = (0..scene.models.len()).filter(|&i| is_bone[i]).collect();
    if bones.is_empty() {
        return None;
    }
    let slot: HashMap<usize, usize> = bones.iter().enumerate().map(|(i, &m)| (m, i)).collect();
    let joints: Vec<Joint> = bones
        .iter()
        .map(|&m| {
            // Nearest ancestor that is a bone too (with a loop guard).
            let mut parent = None;
            let mut cur = scene.models[m].parent;
            for _ in 0..256 {
                let Some(p) = cur.filter(|&p| p < scene.models.len()) else { break };
                if let Some(&s) = slot.get(&p) {
                    parent = Some(s);
                    break;
                }
                cur = scene.models[p].parent;
            }
            let w = bind.get(&m).copied().unwrap_or(worlds[m]);
            let head = c.transform_point3((scene.root * w).transform_point3(Vec3::ZERO));
            Joint { name: scene.models[m].name.clone(), parent, head }
        })
        .collect();
    let mut armature = armature_from_joints(&joints);
    for (i, &model) in bones.iter().enumerate() {
        let w = bind.get(&model).copied().unwrap_or(worlds[model]);
        armature.bones[i].rest_matrix = Some(c * scene.root * w * c.inverse());
    }
    let mut skins = Vec::new();
    for (pi, part) in parts.iter().enumerate() {
        let Some(gi) = scene.models[part.model].geom else { continue };
        let Some(skin) = &scene.geoms[gi].skin else { continue };
        let nv = scene.geoms[gi].verts.len();
        let mut per_cp: Vec<Vec<(usize, f32)>> = vec![Vec::new(); nv];
        for cl in &skin.clusters {
            let Some(&b) = cl.bone.and_then(|b| slot.get(&b)) else { continue };
            for (&i, &w) in cl.indexes.iter().zip(&cl.weights) {
                if let Ok(idx) = usize::try_from(i) {
                    if idx < nv {
                        per_cp[idx].push((b, w));
                    }
                }
            }
        }
        let rows: Vec<Vec<(usize, f32)>> = part.cps.iter().map(|&cp| per_cp.get(cp as usize).cloned().unwrap_or_default()).collect();
        let weights = weights_by_name(&armature, &rows);
        if !weights.is_empty() {
            skins.push((pi, weights));
        }
    }
    Some(ImportedRig { name: format!("{name} Armature"), armature, skins })
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "; FBX 7.4.0 project file\nFBXHeaderExtension: { FBXHeaderVersion: 1003 }\n";
    const SETTINGS: &str = r#"GlobalSettings: {
        Version: 1000
        Properties70: {
            P: "UpAxis", "int", "Integer", "",1
            P: "UpAxisSign", "int", "Integer", "",1
            P: "FrontAxis", "int", "Integer", "",2
            P: "FrontAxisSign", "int", "Integer", "",1
            P: "CoordAxis", "int", "Integer", "",0
            P: "CoordAxisSign", "int", "Integer", "",1
            P: "UnitScaleFactor", "double", "Number", "",1
        }
    }"#;

    /// A 1 m cube in cm, faces counter-clockwise seen from outside.
    const CUBE_GEO: &str = r#"Geometry: 100, "Geometry::Cube", "Mesh" {
        Vertices: *24 {
            a: -50,-50,-50, 50,-50,-50, 50,50,-50, -50,50,-50,
               -50,-50,50, 50,-50,50, 50,50,50, -50,50,50
        }
        PolygonVertexIndex: *24 {
            a: 7,6,2,-4, 0,1,5,-5, 4,5,6,-8, 1,0,3,-3, 5,1,2,-7, 0,4,7,-4
        }
    }"#;

    const CUBE_MODEL: &str = r#"Model: 200, "Model::Cube", "Mesh" {
        Properties70: {
            P: "Lcl Translation", "Lcl Translation", "", "A",0,0,0
            P: "Lcl Rotation", "Lcl Rotation", "", "A",0,0,0
            P: "Lcl Scaling", "Lcl Scaling", "", "A",1,1,1
        }
    }"#;

    const RED_MAT: &str = r#"Material: 300, "Material::Red", "" {
        Properties70: {
            P: "ShadingModel", "KString", "", "", "Phong"
            P: "DiffuseColor", "Color", "", "A",1,0,0
            P: "DiffuseFactor", "Number", "", "A",1
        }
    }"#;

    fn doc(objects: &str, conns: &str) -> String {
        format!("{HEAD}{SETTINGS}\nObjects: {{\n{objects}\n}}\nConnections: {{\n{conns}\n}}\n")
    }

    fn assert_outward(m: &Mesh) {
        let (lo, hi) = m.bounds().unwrap();
        let c = (lo + hi) / 2.0;
        for f in &m.faces {
            let n = m.face_normal(f);
            let d = m.face_center(f) - c;
            assert!(n.dot(d) > 1e-6, "inward face: n={n} d={d}");
        }
    }

    #[test]
    fn ascii_cube() {
        let d = doc(&format!("{CUBE_GEO}\n{CUBE_MODEL}\n{RED_MAT}"), "C: \"OO\",100,200\nC: \"OO\",300,200");
        let out = read(d.as_bytes(), None, "cube").unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].name, "Cube");
        assert_eq!(out[0].color, Some([1.0, 0.0, 0.0, 1.0]));
        assert!(!out[0].mesh.smooth);
        let m = &out[0].mesh;
        assert_eq!(m.faces.len(), 6);
        assert_eq!(m.verts.len(), 8);
        assert_outward(m);
        // Centimetres to metres through the matrix.
        let (s, _, t) = out[0].matrix.to_scale_rotation_translation();
        assert!((s - Vec3::splat(0.01)).length() < 1e-6, "{s}");
        assert!(t.length() < 1e-6, "{t}");
        let pts: Vec<Vec3> = m.verts.iter().map(|v| out[0].matrix.transform_point3(*v)).collect();
        let (lo, hi) = (pts.iter().fold(Vec3::MAX, |a, &b| a.min(b)), pts.iter().fold(Vec3::MIN, |a, &b| a.max(b)));
        assert!((lo - Vec3::splat(-0.5)).length() < 1e-5, "{lo}");
        assert!((hi - Vec3::splat(0.5)).length() < 1e-5, "{hi}");
    }

    #[test]
    fn ascii_hierarchy_places_child() {
        let parent = r#"Model: 201, "Model::Arm", "Null" {
            Properties70: { P: "Lcl Translation", "Lcl Translation", "", "A",100,0,0 }
        }"#;
        let mut model = CUBE_MODEL.replace("200, \"Model::Cube\"", "202, \"Model::Hand\"");
        model = model.replace("\"Lcl Translation\", \"\", \"A\",0,0,0", "\"Lcl Translation\", \"\", \"A\",0,100,0");
        let d = doc(&format!("{CUBE_GEO}\n{parent}\n{model}\n{RED_MAT}"), "C: \"OO\",100,202\nC: \"OO\",202,201\nC: \"OO\",300,202");
        let out = read(d.as_bytes(), None, "rig").unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].name, "Hand");
        // (100,100,0) cm = (1,1,0) m Y-up = (1,0,1) scene.
        let t = out[0].matrix.w_axis.truncate();
        assert!((t - Vec3::new(1.0, 0.0, 1.0)).length() < 1e-5, "{t}");
    }

    #[test]
    fn ascii_two_materials_split() {
        let geo = r#"Geometry: 100, "Geometry::Two", "Mesh" {
            Vertices: *18 { a: 0,0,0, 100,0,0, 0,100,0, 0,0,100, 100,0,100, 0,100,100 }
            PolygonVertexIndex: *6 { a: 0,1,-3, 3,4,-6 }
            LayerElementMaterial: 0 {
                MappingInformationType: "ByPolygon"
                ReferenceInformationType: "IndexToDirect"
                Materials: *2 { a: 0,1 }
            }
        }"#;
        let blue = RED_MAT.replace("300, \"Material::Red\"", "301, \"Material::Blue\"").replace("\"A\",1,0,0", "\"A\",0,0,1");
        let d = doc(&format!("{geo}\n{CUBE_MODEL}\n{RED_MAT}\n{blue}"), "C: \"OO\",100,200\nC: \"OO\",300,200\nC: \"OO\",301,200");
        let out = read(d.as_bytes(), None, "two").unwrap();
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].name, "Cube [Red]");
        assert_eq!(out[0].color, Some([1.0, 0.0, 0.0, 1.0]));
        assert_eq!(out[1].name, "Cube [Blue]");
        assert_eq!(out[1].color, Some([0.0, 0.0, 1.0, 1.0]));

        // Single-object multi-material paths (`read_nodes` & `read_exchange`) keep
        // one mesh with per-polygon `face_materials` + `extra_materials`.
        let nodes = read_nodes(d.as_bytes(), None, "two").unwrap();
        assert_eq!(nodes.len(), 1);
        let mut sc = crate::scene::Scene::default();
        let ids = crate::io::add_to_scene(&mut sc, nodes, Vec3::ZERO);
        let obj = sc.get(ids[0]).unwrap();
        assert_eq!(obj.material_slot_count(), 2);
        assert_eq!(obj.material_at(0).base_color, [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(obj.material_at(1).base_color, [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(obj.mesh().unwrap().face_materials, vec![0, 1]);

        let ex = read_exchange(d.as_bytes(), None, "two", super::super::AnimTiming { fps: 24.0, frame_start: 1.0 }).unwrap();
        let mesh_objs: Vec<_> = ex.objects.iter().filter(|o| o.mesh().is_some()).collect();
        assert_eq!(mesh_objs.len(), 1);
        assert_eq!(mesh_objs[0].material_slot_count(), 2);
        assert_eq!(mesh_objs[0].mesh().unwrap().face_materials, vec![0, 1]);
    }

    #[test]
    fn ascii_normals_uv_skin_anim_parsed() {
        let geo = r#"Geometry: 100, "Geometry::Tri", "Mesh" {
            Vertices: *9 { a: 0,0,0, 100,0,0, 0,100,0 }
            PolygonVertexIndex: *3 { a: 0,1,-3 }
            LayerElementNormal: 0 {
                MappingInformationType: "ByPolygonVertex"
                ReferenceInformationType: "Direct"
                Normals: *9 { a: 0,0,1, 0,0,1, 0,0,1 }
            }
            LayerElementUV: 0 {
                MappingInformationType: "ByPolygonVertex"
                ReferenceInformationType: "Direct"
                UV: *6 { a: 0,0, 1,0, 1,1 }
            }
        }"#;
        let objs = format!(
            "{geo}\n{CUBE_MODEL}\n{RED_MAT}\n\
            Model: 203, \"Model::Bone\", \"LimbNode\" {{}}\n\
            Deformer: 400, \"Deformer::Skin\", \"Skin\" {{}}\n\
            Deformer: 401, \"Deformer::Cluster\", \"Cluster\" {{
                Indexes: *2 {{ a: 0,1 }}
                Weights: *2 {{ a: 1.0,0.5 }}
                Transform: *16 {{ a: 1,0,0,0, 0,1,0,0, 0,0,1,0, 0,0,0,1 }}
                TransformLink: *16 {{ a: 1,0,0,0, 0,1,0,0, 0,0,1,0, 0,0,0,1 }}
            }}\n\
            AnimStack: 500, \"AnimStack::Take 001\", \"\" {{}}\n\
            AnimLayer: 501, \"AnimLayer::Base\", \"\" {{}}\n\
            AnimCurveNode: 502, \"AnimCurveNode::T\", \"\" {{}}\n\
            AnimCurve: 503, \"AnimCurve::X\", \"\" {{
                KeyTime: *2 {{ a: 0,46186158000 }}
                KeyValueFloat: *2 {{ a: 0.0,100.0 }}
            }}"
        );
        let conns = "C: \"OO\",100,200\nC: \"OO\",300,200\nC: \"OO\",400,100\nC: \"OO\",401,400\nC: \"OO\",401,203\n\
            C: \"OO\",501,500\nC: \"OO\",502,501\nC: \"OP\",503,502, \"d|X\"\nC: \"OP\",502,200, \"Lcl Translation\"";
        let scene = build_scene(&parse_ascii(doc(&objs, conns).as_bytes()).unwrap(), None).unwrap();
        assert!(scene.geoms[0].smooth);
        assert_eq!(scene.geoms[0].uvs, Some(vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]]));
        let skin = scene.geoms[0].skin.as_ref().unwrap();
        assert_eq!(skin.clusters.len(), 1);
        assert_eq!(skin.clusters[0].indexes, vec![0, 1]);
        assert_eq!(skin.clusters[0].weights, vec![1.0, 0.5]);
        assert_eq!(skin.clusters[0].mesh_to_bone, Mat4::IDENTITY);
        assert_eq!(skin.clusters[0].bone, scene.model_of.get(&203).copied());
        assert_eq!(scene.anims.len(), 1);
        assert_eq!(scene.anims[0].name, "Take 001");
        assert_eq!(scene.anims[0].curves.len(), 1);
        assert_eq!(scene.anims[0].curves[0].channel, 0);
        assert_eq!(scene.anims[0].curves[0].property, "Lcl Translation");
        assert_eq!(scene.anims[0].curves[0].keys, vec![(0.0, 0.0), (1.0, 100.0)]);
        assert_eq!((scene.anims[0].begin, scene.anims[0].end), (0.0, 1.0));
        let exchange = read_exchange(doc(&objs, conns).as_bytes(), None, "T", super::super::AnimTiming { fps: 24., frame_start: 1. }).unwrap();
        assert_eq!(exchange.clips[0].name, "Take 001");
        let mut imported_scene = crate::scene::Scene::default();
        let ids = exchange.append(&mut imported_scene, Vec3::ZERO);
        let model = ids.iter().copied().find(|&id| imported_scene.get(id).unwrap().name == "Cube").unwrap();
        let mut max_error = 0f32;
        for frame in [25., 1., 13., 7.] {
            let sample = imported_scene.sample_animation(frame);
            let actual = sample.world_matrix(model).transform_point3(Vec3::ZERO);
            let expected = y_to_z_matrix() * scene.root * animated_local(&scene.models[0].source, &[("Lcl Translation", 0, (frame - 1.) / 24. * 100.)]);
            max_error = max_error.max(actual.distance(expected.transform_point3(Vec3::ZERO)));
        }
        println!("FBX named take: frames=4 objects={} max_translation_error={max_error:e}", ids.len());
        assert!(max_error < 1e-5);
        // The rig reaches the scene: one bone, cluster weights per mesh vertex.
        let rigged = read_rigged(doc(&objs, conns).as_bytes(), None, "T").unwrap();
        assert_eq!(rigged.rigs.len(), 1);
        let rig = &rigged.rigs[0];
        assert_eq!(rig.armature.bones.len(), 1);
        assert_eq!(rig.armature.bones[0].name, "Bone");
        assert_eq!(rig.skins.len(), 1);
        let (mi, w) = &rig.skins[0];
        assert_eq!(rigged.meshes[*mi].mesh.verts.len(), 3);
        assert_eq!(w["Bone"], vec![1.0, 1.0, 0.0]);
        // …and the mesh itself still imports.
        let out = read(doc(&objs, conns).as_bytes(), None, "tri").unwrap();
        assert_eq!(out.len(), 1);
        assert!(out[0].mesh.smooth);
    }

    #[test]
    fn euler_orders_match_ufbx() {
        // XYZ means Rz·Ry·Rx; ZYX means Rx·Ry·Rz.
        let a = euler_mat([90.0, 90.0, 0.0], 0).transform_vector3(Vec3::Z);
        assert!((a - Vec3::NEG_Y).length() < 1e-5, "{a}");
        let b = euler_mat([90.0, 90.0, 0.0], 5).transform_vector3(Vec3::Z);
        assert!((b - Vec3::X).length() < 1e-5, "{b}");
    }

    /// The same cube in a Z-up file: control points run through the
    /// inverse root map (x,y,z) -> (x,-z,y), a rotation, so the faces stay
    /// counter-clockwise in file space.
    const CUBE_GEO_ZUP: &str = r#"Geometry: 100, "Geometry::Cube", "Mesh" {
        Vertices: *24 {
            a: -50,50,-50, 50,50,-50, 50,50,50, -50,50,50,
               -50,-50,-50, 50,-50,-50, 50,-50,50, -50,-50,50
        }
        PolygonVertexIndex: *24 {
            a: 7,6,2,-4, 0,1,5,-5, 4,5,6,-8, 1,0,3,-3, 5,1,2,-7, 0,4,7,-4
        }
    }"#;

    #[test]
    fn z_up_file_converts() {
        // Max-style basis: right +X, up +Z, front -Y.
        let settings = SETTINGS
            .replace("\"UpAxis\", \"int\", \"Integer\", \"\",1", "\"UpAxis\", \"int\", \"Integer\", \"\",2")
            .replace("\"FrontAxis\", \"int\", \"Integer\", \"\",2", "\"FrontAxis\", \"int\", \"Integer\", \"\",1")
            .replace("\"FrontAxisSign\", \"int\", \"Integer\", \"\",1", "\"FrontAxisSign\", \"int\", \"Integer\", \"\",-1");
        let d = format!("{HEAD}{settings}\nObjects: {{\n{CUBE_GEO_ZUP}\n{CUBE_MODEL}\n{RED_MAT}\n}}\nConnections: {{\nC: \"OO\",100,200\nC: \"OO\",300,200\n}}\n");
        let out = read(d.as_bytes(), None, "cube").unwrap();
        let m = &out[0].mesh;
        assert_outward(m);
        let pts: Vec<Vec3> = m.verts.iter().map(|v| out[0].matrix.transform_point3(*v)).collect();
        let (lo, hi) = (pts.iter().fold(Vec3::MAX, |a, &b| a.min(b)), pts.iter().fold(Vec3::MIN, |a, &b| a.max(b)));
        assert!((lo - Vec3::splat(-0.5)).length() < 1e-5, "{lo}");
        assert!((hi - Vec3::splat(0.5)).length() < 1e-5, "{hi}");
    }

    #[test]
    fn mirrored_model_keeps_outward_faces() {
        let model = CUBE_MODEL.replace("\"A\",1,1,1", "\"A\",-1,1,1");
        let d = doc(&format!("{CUBE_GEO}\n{model}\n{RED_MAT}"), "C: \"OO\",100,200\nC: \"OO\",300,200");
        let out = read(d.as_bytes(), None, "cube").unwrap();
        // The mirrored matrix flips orientation, so the stored faces are
        // reversed: outward in scene space.
        let mut scene = out[0].mesh.clone();
        for v in &mut scene.verts {
            *v = out[0].matrix.transform_point3(*v);
        }
        assert_outward(&scene);
    }

    #[test]
    fn rejects() {
        assert!(read(b"junk", None, "x").is_err());
        assert!(read(b"; FBX 7.4 comment but nothing else", None, "x").is_err());
        let d = doc("", "");
        assert!(read(d.as_bytes(), None, "x").is_err());
        // Truncated binary and bad version.
        let mut bad = b"Kaydara FBX Binary  \x00\x1a\x00".to_vec();
        bad.extend_from_slice(&7400u32.to_le_bytes());
        bad.extend_from_slice(&[1, 2, 3]);
        assert!(read(&bad, None, "x").is_err());
        let mut ver = b"Kaydara FBX Binary  \x00\x1a\x00".to_vec();
        ver.extend_from_slice(&1234u32.to_le_bytes());
        assert!(read(&ver, None, "x").is_err());
    }

    // ------------------------------------------------------------ binary

    fn bp_i64(v: i64) -> Vec<u8> {
        let mut o = vec![b'L'];
        o.extend_from_slice(&v.to_le_bytes());
        o
    }
    fn bp_str(s: &str) -> Vec<u8> {
        let mut o = vec![b'S'];
        o.extend_from_slice(&(s.len() as u32).to_le_bytes());
        o.extend_from_slice(s.as_bytes());
        o
    }
    fn bp_f64a(v: &[f64], zlib: bool) -> Vec<u8> {
        let raw: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
        bp_array(b'd', v.len(), &raw, zlib)
    }
    fn bp_i32a(v: &[i32], zlib: bool) -> Vec<u8> {
        let raw: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
        bp_array(b'i', v.len(), &raw, zlib)
    }
    fn bp_array(t: u8, n: usize, raw: &[u8], zlib: bool) -> Vec<u8> {
        let mut o = vec![t];
        o.extend_from_slice(&(n as u32).to_le_bytes());
        if zlib {
            let c = miniz_oxide::deflate::compress_to_vec_zlib(raw, 6);
            o.extend_from_slice(&1u32.to_le_bytes());
            o.extend_from_slice(&(c.len() as u32).to_le_bytes());
            o.extend_from_slice(&c);
        } else {
            o.extend_from_slice(&0u32.to_le_bytes());
            o.extend_from_slice(&(raw.len() as u32).to_le_bytes());
            o.extend_from_slice(raw);
        }
        o
    }
    /// A 32-bit node record (FBX 7.4).
    fn bnode(name: &str, props: &[Vec<u8>], children: &[Vec<u8>]) -> Vec<u8> {
        let plen: usize = props.iter().map(|p| p.len()).sum();
        let clen: usize = children.iter().map(|c| c.len()).sum();
        let null = if children.is_empty() { 0 } else { 13 };
        let total = 13 + name.len() + plen + clen + null;
        let mut o = Vec::with_capacity(total);
        // end / num props / prop list len are patched below (relative).
        let base = 0usize;
        o.extend_from_slice(&((base + total) as u32).to_le_bytes());
        o.extend_from_slice(&(props.len() as u32).to_le_bytes());
        o.extend_from_slice(&(plen as u32).to_le_bytes());
        o.push(name.len() as u8);
        o.extend_from_slice(name.as_bytes());
        for p in props {
            o.extend_from_slice(p);
        }
        for c in children {
            o.extend_from_slice(c);
        }
        if !children.is_empty() {
            o.extend_from_slice(&[0u8; 13]);
        }
        o
    }

    fn binary_doc(zlib: bool) -> Vec<u8> {
        let verts: Vec<f64> = vec![-50.0, -50.0, 0.0, 50.0, -50.0, 0.0, 50.0, 50.0, 0.0, -50.0, 50.0, 0.0];
        let geo = bnode(
            "Geometry",
            &[bp_i64(100), bp_str("Geometry::Quad"), bp_str("Mesh")],
            &[
                bnode("Vertices", &[bp_f64a(&verts, zlib)], &[]),
                bnode("PolygonVertexIndex", &[bp_i32a(&[0, 1, 2, -4], zlib)], &[]),
            ],
        );
        let model = bnode("Model", &[bp_i64(200), bp_str("Model::Quad"), bp_str("Mesh")], &[]);
        let objects = bnode("Objects", &[], &[geo, model]);
        let conns = bnode("Connections", &[], &[bnode("C", &[bp_str("OO"), bp_i64(100), bp_i64(200)], &[])]);
        let mut b = b"Kaydara FBX Binary  \x00\x1a\x00".to_vec();
        b.extend_from_slice(&7400u32.to_le_bytes());
        // Patch relative offsets to absolute: rebuild with running offset.
        let mut out = Vec::new();
        for top in [objects, conns] {
            patch(&top, b.len() + out.len(), &mut out);
        }
        b.extend(out);
        b
    }

    /// Rewrite the end offsets of `node` (built relative to its own
    /// start) to absolute file offsets.
    fn patch(node: &[u8], base: usize, out: &mut Vec<u8>) {
        let rel = u32::from_le_bytes(node[0..4].try_into().unwrap()) as usize;
        let plen = u32::from_le_bytes(node[8..12].try_into().unwrap()) as usize;
        let nlen = node[12] as usize;
        let head = 13 + nlen + plen;
        out.extend_from_slice(&((base + rel) as u32).to_le_bytes());
        out.extend_from_slice(&node[4..head]);
        let mut o = head;
        while o < rel {
            if node[o..o + 13].iter().all(|&x| x == 0) {
                out.extend_from_slice(&[0u8; 13]);
                break;
            }
            let crel = u32::from_le_bytes(node[o..o + 4].try_into().unwrap()) as usize;
            patch(&node[o..o + crel], base + o, out);
            o += crel;
        }
    }

    #[test]
    fn binary_quad_raw_and_zlib() {
        for zlib in [false, true] {
            let b = binary_doc(zlib);
            let out = read(&b, None, "quad").unwrap();
            assert_eq!(out.len(), 1);
            assert_eq!(out[0].name, "Quad");
            assert_eq!(out[0].mesh.faces.len(), 1);
            assert_eq!(out[0].mesh.verts.len(), 4);
            let n = out[0].mesh.face_normal(&out[0].mesh.faces[0]);
            assert!((n - Vec3::new(0.0, -1.0, 0.0)).length() < 1e-5, "{n}");
        }
    }
}
