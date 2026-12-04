//! Blender `.blend` files without Blender: the file carries a description
//! of its own structures («DNA»), used to find the shown mesh objects,
//! their meshes (with Mirror/Array/Subdivision modifiers applied),
//! material base colours and where each object is. Curves, text and
//! armatures are not evaluated. Blender is Z-up like the scene, so no
//! axis conversion is needed. UVs and image bytes are parsed for #3.

use super::{fbx::find_image_bytes, ImportKind, ImportNode, Imported};
use crate::mesh::Mesh;
use glam::{Mat4, Vec2, Vec3};
use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

const CD_MVERT: i64 = 0;
const CD_MLOOPUV: i64 = 16;
const CD_MPOLY: i64 = 25;
const CD_MLOOP: i64 = 26;
const CD_PROP_INT32: i64 = 11;
const CD_PROP_BOOL: i64 = 50;
const CD_PROP_FLOAT2: i64 = 49;
const CD_PROP_FLOAT3: i64 = 48;
const MAX_SDNA: usize = 65536;
const MAX_BLOCKS: usize = 4_000_000;
const MAX_MESH_ELEMS: usize = 64_000_000;
const DECOMPRESS_LIMIT: usize = 512 * 1024 * 1024;

pub fn read(bytes: &[u8], dir: Option<&Path>, name: &str) -> Result<Vec<Imported>, String> {
    let file = BlendFile::parse(bytes, dir)?;
    file.import(name)
}

/// Read a `.blend` file into `ImportNode`s where each Blender mesh object
/// stays a single mesh with per-face `face_materials` and `extra_materials`
/// (preserving all `MPoly::mat_nr` / `material_index` material slots).
pub fn read_nodes(bytes: &[u8], dir: Option<&Path>, name: &str) -> Result<Vec<ImportNode>, String> {
    let file = BlendFile::parse(bytes, dir)?;
    file.import_nodes(name)
}

// ---------------------------------------------------------------- file structure

#[derive(Clone, Copy, PartialEq)]
enum Prim {
    Float,
    Int,
    UInt,
    Short,
    UShort,
    Byte,
    Long,
    Other,
}

struct Field {
    off: usize,
    prim: Prim,
    def: Option<usize>,
    ptr: bool,
    size: usize,
}

struct StructDef {
    size: usize,
    fields: HashMap<String, Field>,
}

struct Block {
    code: [u8; 4],
    sdna: usize,
    nr: usize,
    off: usize,
}

impl Block {
    #[inline]
    fn code_eq(&self, tag: &[u8]) -> bool {
        let mut n = 4;
        while n > 0 && self.code[n - 1] == 0 {
            n -= 1;
        }
        &self.code[..n] == tag
    }
}

enum PtrBlocks {
    One(usize),
    Many(Vec<usize>),
}

#[derive(Clone, Copy)]
struct View {
    def: usize,
    off: usize,
    ok: bool,
}

struct BlendFile<'a> {
    b: Cow<'a, [u8]>,
    ptr: usize,
    blocks: Vec<Block>,
    by_ptr_all: super::FastMap<u64, PtrBlocks>,
    defs: Vec<StructDef>,
    def_of: HashMap<String, usize>,
    sdna_def: Vec<usize>, // sdna index -> def (usize::MAX when unknown)
    mirror_name: Option<usize>,
    array_name: Option<usize>,
    subsurf_name: Option<usize>,
    dir: Option<PathBuf>,
    mat_cache: HashMap<usize, BlendMat>,
}

struct BlendMesh {
    name: String,
    mesh: Mesh,
    matrix: Mat4,
    color: [f32; 4],
    #[allow(dead_code)] // TODO(#3): per-corner UVs (aligned with the modifier output).
    uvs: Option<Vec<f32>>,
}

struct Layer {
    layer_type: i64,
    name: String,
    data: u64,
}

fn find_layer<'l>(ls: &'l [Layer], t: i64, name: &str) -> Option<&'l Layer> {
    ls.iter().find(|l| l.layer_type == t && (name.is_empty() || l.name == name))
}

struct Poly {
    pos: Vec<f32>,
    uv: Option<Vec<f32>>,
    starts: Vec<i64>,
    counts: Vec<i64>,
    corner: Vec<i64>,
    mat: Vec<i64>,
    smooth: Vec<bool>,
}

#[derive(Clone)]
struct BlendMat {
    name: String,
    color: [f32; 4],
    #[allow(dead_code)] // TODO(#3): roughness/metallic of the Principled node.
    roughness: f32,
    #[allow(dead_code)] // TODO(#3): see roughness.
    metallic: f32,
    #[allow(dead_code)] // TODO(#3): image bytes.
    image: Option<BlendImage>,
}

#[allow(dead_code)] // TODO(#3): see BlendMat.
#[derive(Clone)]
struct BlendImage {
    name: String,
    data: Vec<u8>,
}

impl<'a> BlendFile<'a> {
    fn parse(bytes: &'a [u8], dir: Option<&Path>) -> Result<Self, String> {
        let mut b: Cow<'a, [u8]> = Cow::Borrowed(bytes);
        if b.len() >= 4 && b[0] == 0x28 && b[1] == 0xB5 && b[2] == 0x2F && b[3] == 0xFD {
            return Err("this .blend is saved compressed (Zstd); in Blender turn «Compress» off when saving (File → Save As → ⚙) or export glTF / FBX".into());
        }
        if b.len() >= 2 && b[0] == 0x1F && b[1] == 0x8B {
            b = Cow::Owned(gunzip(&b)?);
        }
        if b.len() < 12 || &b[0..7] != b"BLENDER" {
            return Err("not a Blender file (.blend) or it is corrupt".into());
        }
        if b[7] != 0x2D && b[7] != 0x5F {
            return Err("this .blend is from a newer Blender than ATLAS reads; in Blender: File → Export → glTF (.glb)".into());
        }
        if b[8] != 0x76 {
            return Err("this .blend was saved on a very old «big endian» computer".into());
        }
        let mut f = Self {
            b,
            ptr: if bytes[7] == 0x2D { 8 } else { 4 },
            blocks: Vec::new(),
            by_ptr_all: super::FastMap::default(),
            defs: Vec::new(),
            def_of: HashMap::new(),
            sdna_def: Vec::new(),
            mirror_name: None,
            array_name: None,
            subsurf_name: None,
            dir: dir.map(|p| p.to_path_buf()),
            mat_cache: HashMap::new(),
        };
        // NOTE: ptr was read from `bytes`, same as `b` unless gunzipped.
        f.ptr = if f.b[7] == 0x2D { 8 } else { 4 };
        f.read_blocks()?;
        f.read_sdna()?;
        f.mirror_name = f.def_of.get("MirrorModifierData").copied();
        f.array_name = f.def_of.get("ArrayModifierData").copied();
        f.subsurf_name = f.def_of.get("SubsurfModifierData").copied();
        Ok(f)
    }

    // ------------------------------------------------------------ raw reads

    fn s32(&self, o: usize) -> i32 {
        self.b.get(o..o + 4).map(|s| i32::from_le_bytes([s[0], s[1], s[2], s[3]])).unwrap_or(0)
    }

    fn f32(&self, o: usize) -> f32 {
        self.b.get(o..o + 4).map(|s| f32::from_le_bytes([s[0], s[1], s[2], s[3]])).unwrap_or(0.0)
    }

    fn ptr_at(&self, o: usize) -> u64 {
        if self.ptr == 8 {
            self.b.get(o..o + 8).map(|s| u64::from_le_bytes(s.try_into().unwrap())).unwrap_or(0)
        } else {
            self.b.get(o..o + 4).map(|s| u32::from_le_bytes(s.try_into().unwrap()) as u64).unwrap_or(0)
        }
    }

    fn cstr_at(&self, o: usize, max: usize) -> (String, usize) {
        let mut e = o;
        while e < self.b.len() && e < o + max && self.b[e] != 0 {
            e += 1;
        }
        (String::from_utf8_lossy(self.b.get(o..e).unwrap_or(&[])).into_owned(), e)
    }

    // ------------------------------------------------------------ blocks & DNA

    fn read_blocks(&mut self) -> Result<(), String> {
        let mut p = 12;
        let hsize = 16 + self.ptr;
        while p + hsize <= self.b.len() {
            let code: [u8; 4] = self.b[p..p + 4].try_into().unwrap();
            let length = self.s32(p + 4);
            let old = self.ptr_at(p + 8);
            let sdna = self.s32(p + 8 + self.ptr);
            let nr = self.s32(p + 12 + self.ptr);
            if &code == b"ENDB" {
                break;
            }
            if length < 0 || p + hsize + length as usize > self.b.len() {
                return Err("the .blend is cut off".into());
            }
            if self.blocks.len() >= MAX_BLOCKS {
                return Err("the .blend has too many blocks".into());
            }
            let bi = self.blocks.len();
            match self.by_ptr_all.entry(old) {
                std::collections::hash_map::Entry::Vacant(e) => {
                    e.insert(PtrBlocks::One(bi));
                }
                std::collections::hash_map::Entry::Occupied(mut e) => match e.get_mut() {
                    PtrBlocks::One(prev) => {
                        let first = *prev;
                        *e.get_mut() = PtrBlocks::Many(vec![first, bi]);
                    }
                    PtrBlocks::Many(v) => v.push(bi),
                },
            }
            self.blocks.push(Block { code, sdna: sdna.max(0) as usize, nr: nr.max(0) as usize, off: p + hsize });
            p += hsize + length as usize;
        }
        Ok(())
    }

    fn read_sdna(&mut self) -> Result<(), String> {
        let dna = self.blocks.iter().find(|b| b.code_eq(b"DNA1")).map(|b| b.off).ok_or_else(|| "the .blend does not describe its contents (no DNA1)".to_string())?;
        if self.b.get(dna..dna + 4) != Some(b"SDNA".as_slice()) {
            return Err("invalid .blend description".into());
        }
        let bad = || "invalid .blend description".to_string();
        let mut sp = dna + 4;
        let expect = |tag: &[u8], sp: &mut usize| -> bool {
            *sp = (*sp + 3) & !3;
            if self.b.get(*sp..*sp + 4) != Some(tag) {
                return false;
            }
            *sp += 4;
            true
        };
        if !expect(b"NAME", &mut sp) {
            return Err(bad());
        }
        let mut names = Vec::new();
        let n = self.s32(sp).max(0) as usize;
        sp += 4;
        if n > MAX_SDNA {
            return Err(bad());
        }
        for _ in 0..n {
            let (s, e) = self.cstr_at(sp, 4096);
            names.push(s);
            sp = e + 1;
        }
        if !expect(b"TYPE", &mut sp) {
            return Err(bad());
        }
        let mut types = Vec::new();
        let n = self.s32(sp).max(0) as usize;
        sp += 4;
        if n > MAX_SDNA {
            return Err(bad());
        }
        for _ in 0..n {
            let (s, e) = self.cstr_at(sp, 4096);
            types.push(s);
            sp = e + 1;
        }
        if !expect(b"TLEN", &mut sp) {
            return Err(bad());
        }
        let mut tlen = Vec::with_capacity(n);
        for _ in 0..n {
            tlen.push(self.b.get(sp..sp + 2).map(|s| u16::from_le_bytes([s[0], s[1]]) as usize).unwrap_or(0));
            sp += 2;
        }
        if !expect(b"STRC", &mut sp) {
            return Err(bad());
        }
        let ns = self.s32(sp).max(0) as usize;
        sp += 4;
        if ns > MAX_SDNA {
            return Err(bad());
        }
        let u16_at = |o: usize, slf: &Self| -> usize {
            slf.b.get(o..o + 2).map(|s| u16::from_le_bytes([s[0], s[1]]) as usize).unwrap_or(0)
        };
        // Raw structs: (type index, [(field type, field name)]).
        let mut raw: Vec<(usize, Vec<(usize, usize)>)> = Vec::with_capacity(ns.min(4096));
        for _ in 0..ns {
            let t = u16_at(sp, self);
            let nf = u16_at(sp + 2, self);
            sp += 4;
            if t >= types.len() || nf > MAX_SDNA {
                return Err(bad());
            }
            let mut fields = Vec::with_capacity(nf.min(4096));
            for _ in 0..nf {
                let ft = u16_at(sp, self).min(types.len().saturating_sub(1));
                let fn_ = u16_at(sp + 2, self).min(names.len().saturating_sub(1));
                sp += 4;
                fields.push((ft, fn_));
            }
            raw.push((t, fields));
        }
        // Definitions first (names known up front so fields can link).
        for (t, _) in &raw {
            let name = types[*t].clone();
            if !self.def_of.contains_key(&name) {
                let idx = self.defs.len();
                self.def_of.insert(name, idx);
                self.defs.push(StructDef { size: tlen[*t], fields: HashMap::new() });
            }
        }
        // Then field offsets (packed, as Blender writes them).
        for (t, fields) in &raw {
            let idx = self.def_of[&types[*t]];
            let mut off = 0usize;
            let mut map = HashMap::new();
            for (ft, fn_) in fields {
                let fname = &names[*fn_];
                let is_ptr = fname.starts_with('*') || fname.starts_with("(*");
                let mut bas = fname.as_str();
                let mut count = 1usize;
                if let Some(br) = fname.find('[') {
                    bas = &fname[..br];
                    for part in fname[br..].split('[').skip(1) {
                        if let Ok(d) = part.trim_end_matches(']').parse::<usize>() {
                            count = count.saturating_mul(d.max(1));
                        }
                    }
                }
                let bas = bas.replace(['*', '(', ')'], "");
                let prim = match types[*ft].as_str() {
                    "float" | "double" => Prim::Float,
                    "int" | "int32_t" => Prim::Int,
                    "uint" | "uint32_t" => Prim::UInt,
                    "short" => Prim::Short,
                    "ushort" | "uint16_t" => Prim::UShort,
                    "char" | "uchar" | "int8_t" | "uint8_t" => Prim::Byte,
                    "int64_t" | "uint64_t" => Prim::Long,
                    _ => Prim::Other,
                };
                let size = (if is_ptr { self.ptr } else { tlen[*ft] }).saturating_mul(count);
                map.insert(bas, Field { off, prim, def: self.def_of.get(&types[*ft]).copied(), ptr: is_ptr, size });
                off = off.saturating_add(size);
            }
            self.defs[idx].fields = map;
        }
        self.sdna_def = raw.iter().map(|(t, _)| self.def_of.get(&types[*t]).copied().unwrap_or(usize::MAX)).collect();
        Ok(())
    }

    // ------------------------------------------------------------ views

    /// The block a pointer names. Blender 3.x writes some mesh data
    /// from temporary arrays, so one old address can name blocks of
    /// different meshes: a pointer belongs to the first such block after
    /// the data-block being read (`ctx`).
    fn block_of(&self, p: u64, ctx: Option<usize>) -> Option<usize> {
        if p == 0 {
            return None;
        }
        match self.by_ptr_all.get(&p)? {
            PtrBlocks::One(bi) => Some(*bi),
            PtrBlocks::Many(all) => {
                let Some(ctx) = ctx else { return all.last().copied() };
                let pos = all.partition_point(|&i| i <= ctx);
                all.get(pos).copied().or_else(|| all.last().copied())
            }
        }
    }

    fn struct_at(&self, bi: usize, idx: usize) -> View {
        let bad = View { def: 0, off: 0, ok: false };
        let Some(bl) = self.blocks.get(bi) else { return bad };
        let Some(&def) = self.sdna_def.get(bl.sdna) else { return bad };
        if def == usize::MAX || def >= self.defs.len() {
            return bad;
        }
        let off = bl.off + idx.saturating_mul(self.defs[def].size);
        if off + self.defs[def].size > self.b.len() {
            return bad;
        }
        View { def, off, ok: true }
    }

    fn field<'b>(&'b self, st: &View, name: &str) -> Option<(&'b Field, usize)> {
        if !st.ok {
            return None;
        }
        let f = self.defs.get(st.def)?.fields.get(name)?;
        let o = st.off + f.off;
        if o + f.size.min(8) > self.b.len() {
            return None;
        }
        Some((f, o))
    }

    fn ptr_of(&self, st: &View, name: &str) -> u64 {
        match self.field(st, name) {
            Some((f, o)) if f.ptr => self.ptr_at(o),
            _ => 0,
        }
    }

    fn read_field_int(&self, base_off: usize, field: Option<&Field>, def: i64) -> i64 {
        let Some(f) = field else { return def };
        let o = base_off + f.off;
        if o + f.size.min(8) > self.b.len() {
            return def;
        }
        if f.ptr {
            return self.ptr_at(o) as i64;
        }
        let b = &self.b;
        match f.prim {
            Prim::Byte => b.get(o).copied().unwrap_or(0) as i64,
            Prim::Short => b.get(o..o + 2).map(|s| i16::from_le_bytes([s[0], s[1]]) as i64).unwrap_or(def),
            Prim::UShort => b.get(o..o + 2).map(|s| u16::from_le_bytes([s[0], s[1]]) as i64).unwrap_or(def),
            Prim::Int => b.get(o..o + 4).map(|s| i32::from_le_bytes(s.try_into().unwrap()) as i64).unwrap_or(def),
            Prim::UInt => b.get(o..o + 4).map(|s| u32::from_le_bytes(s.try_into().unwrap()) as i64).unwrap_or(def),
            Prim::Long => b.get(o..o + 8).map(|s| i64::from_le_bytes(s.try_into().unwrap())).unwrap_or(def),
            Prim::Float => b.get(o..o + 4).map(|s| f32::from_le_bytes(s.try_into().unwrap()) as i64).unwrap_or(def),
            Prim::Other => def,
        }
    }

    fn int_of(&self, st: &View, name: &str, def: i64) -> i64 {
        let Some((f, o)) = self.field(st, name) else { return def };
        if f.ptr {
            return self.ptr_at(o) as i64;
        }
        let b = &self.b;
        match f.prim {
            Prim::Byte => b.get(o).copied().unwrap_or(0) as i64,
            Prim::Short => b.get(o..o + 2).map(|s| i16::from_le_bytes([s[0], s[1]]) as i64).unwrap_or(def),
            Prim::UShort => b.get(o..o + 2).map(|s| u16::from_le_bytes([s[0], s[1]]) as i64).unwrap_or(def),
            Prim::Int => b.get(o..o + 4).map(|s| i32::from_le_bytes(s.try_into().unwrap()) as i64).unwrap_or(def),
            Prim::UInt => b.get(o..o + 4).map(|s| u32::from_le_bytes(s.try_into().unwrap()) as i64).unwrap_or(def),
            Prim::Long => b.get(o..o + 8).map(|s| i64::from_le_bytes(s.try_into().unwrap())).unwrap_or(def),
            Prim::Float => b.get(o..o + 4).map(|s| f32::from_le_bytes(s.try_into().unwrap()) as i64).unwrap_or(def),
            Prim::Other => def,
        }
    }

    fn float_of(&self, st: &View, name: &str, def: f32) -> f32 {
        match self.field(st, name) {
            Some((f, o)) if f.prim == Prim::Float => self.f32(o),
            _ => def,
        }
    }

    fn floats_of(&self, st: &View, name: &str) -> Vec<f32> {
        let Some((f, o)) = self.field(st, name) else { return Vec::new() };
        if f.prim != Prim::Float {
            return Vec::new();
        }
        (0..f.size / 4).map(|i| self.f32(o + i * 4)).collect()
    }

    fn str_of(&self, st: &View, name: &str) -> String {
        let Some((f, o)) = self.field(st, name) else { return String::new() };
        self.cstr_at(o, f.size).0
    }

    fn sub(&self, st: &View, name: &str) -> View {
        let bad = View { def: 0, off: 0, ok: false };
        let Some((f, o)) = self.field(st, name) else { return bad };
        let Some(def) = f.def else { return bad };
        if def >= self.defs.len() || o + self.defs[def].size > self.b.len() {
            return bad;
        }
        View { def, off: o, ok: st.ok }
    }

    fn first(&self, st: &View, names: &[&str]) -> Option<String> {
        names.iter().find(|n| self.field(st, n).is_some()).map(|s| s.to_string())
    }

    fn id_name(&self, st: &View) -> String {
        let n = self.str_of(&self.sub(st, "id"), "name");
        n.get(2..).unwrap_or(&n).to_string()
    }

    // ------------------------------------------------------------ objects

    fn mat4(&self, st: &View, name: &str) -> Mat4 {
        let f = self.floats_of(st, name);
        if f.len() >= 16 {
            Mat4::from_cols_slice(&f[..16])
        } else {
            Mat4::IDENTITY
        }
    }

    fn local_matrix(&self, ob: &View) -> Mat4 {
        let loc = self.floats_of(ob, "loc");
        let rot = self.floats_of(ob, "rot");
        let mut size = self.floats_of(ob, "scale");
        if size.len() < 3 {
            size = self.floats_of(ob, "size");
        }
        let (rx, ry, rz) = (rot.first().copied().unwrap_or(0.0), rot.get(1).copied().unwrap_or(0.0), rot.get(2).copied().unwrap_or(0.0));
        // Euler XYZ: R = Rz * Ry * Rx.
        let m = Mat4::from_rotation_z(rz) * Mat4::from_rotation_y(ry) * Mat4::from_rotation_x(rx);
        let s = Vec3::new(size.first().copied().unwrap_or(1.0), size.get(1).copied().unwrap_or(1.0), size.get(2).copied().unwrap_or(1.0));
        let mut m = m * Mat4::from_scale(s);
        if loc.len() >= 3 {
            m.w_axis.x = loc[0];
            m.w_axis.y = loc[1];
            m.w_axis.z = loc[2];
        }
        m
    }

    fn object_matrix(&self, ob: &View, ctx: Option<usize>) -> Mat4 {
        if let Some(key) = self.first(ob, &["object_to_world", "obmat"]) {
            let f = self.floats_of(ob, &key);
            if f.len() >= 16 {
                return Mat4::from_cols_slice(&f[..16]);
            }
        }
        // Newer files keep only the local values: parent × parent-inverse × local.
        let mut m = self.local_matrix(ob);
        let mut cur = *ob;
        let mut parent = self.block_of(self.ptr_of(ob, "parent"), ctx);
        for _ in 0..32 {
            let Some(pb) = parent else { break };
            let pinv = self.mat4(&cur, "parentinv");
            let po = self.struct_at(pb, 0);
            m = self.local_matrix(&po) * pinv * m;
            cur = po;
            parent = self.block_of(self.ptr_of(&po, "parent"), ctx);
        }
        m
    }

    /// Objects that are not part of the model: hidden with «H» in the view
    /// layer and bone shapes (pose channel «custom»).
    fn helper_objects(&self) -> HashSet<usize> {
        let mut r = HashSet::new();
        let pose_def = self.def_of.get("bPoseChannel").copied();
        for (i, bl) in self.blocks.iter().enumerate() {
            let is_pose = self.sdna_def.get(bl.sdna).is_some_and(|&d| Some(d) == pose_def);
            if !is_pose {
                continue;
            }
            for k in 0..bl.nr.max(1) {
                if let Some(o) = self.block_of(self.ptr_of(&self.struct_at(i, k), "custom"), None) {
                    r.insert(o);
                }
            }
        }
        let Some(sc) = self.blocks.iter().position(|b| b.code_eq(b"SC")) else { return r };
        let scene = self.struct_at(sc, 0);
        let Some(vlb) = self.block_of(self.ptr_of(&self.sub(&scene, "view_layers"), "first"), Some(sc)) else { return r };
        let vl = self.struct_at(vlb, 0);
        let mut bb = self.block_of(self.ptr_of(&self.sub(&vl, "object_bases"), "first"), Some(sc));
        for _ in 0..100000 {
            let Some(b) = bb else { break };
            let bs = self.struct_at(b, 0);
            if self.int_of(&bs, "flag", 0) & (1 << 8) != 0 {
                if let Some(o) = self.block_of(self.ptr_of(&bs, "object"), Some(sc)) {
                    r.insert(o);
                }
            }
            bb = self.block_of(self.ptr_of(&bs, "next"), Some(sc));
        }
        r
    }

    /// Object blocks in the first scene's collections, skipping
    /// collections that are hidden or excluded; `None` when not found.
    fn scene_objects(&self) -> Option<HashSet<usize>> {
        let sc = self.blocks.iter().position(|b| b.code_eq(b"SC"))?;
        let scene = self.struct_at(sc, 0);
        let master = self.block_of(self.ptr_of(&scene, "master_collection"), None)?;
        // Collections excluded or hidden in the view layer.
        let mut excluded = HashSet::new();
        let layers = self.sub(&scene, "view_layers");
        if let Some(vlb) = self.block_of(self.ptr_of(&layers, "first"), None) {
            let vl = self.struct_at(vlb, 0);
            let lcs = self.sub(&vl, "layer_collections");
            let mut stack = Vec::new();
            if let Some(lc) = self.block_of(self.ptr_of(&lcs, "first"), None) {
                stack.push(lc);
            }
            for _ in 0..20000 {
                let Some(cur) = stack.pop() else { break };
                let l = self.struct_at(cur, 0);
                let flag = self.int_of(&l, "flag", 0);
                let col = self.block_of(self.ptr_of(&l, "collection"), None);
                // LAYER_COLLECTION_EXCLUDE (1 << 4), LAYER_COLLECTION_HIDE (1 << 6)
                if let Some(col) = col {
                    if flag & (1 << 4) != 0 || flag & (1 << 6) != 0 {
                        excluded.insert(col);
                    }
                }
                if let Some(nx) = self.block_of(self.ptr_of(&l, "next"), None) {
                    stack.push(nx);
                }
                if let Some(ch) = self.block_of(self.ptr_of(&self.sub(&l, "layer_collections"), "first"), None) {
                    stack.push(ch);
                }
            }
        }
        let mut found = HashSet::new();
        let mut seen = HashSet::new();
        let mut todo = vec![master];
        while let Some(c) = todo.pop() {
            if seen.len() >= 10000 {
                break;
            }
            if !seen.insert(c) || excluded.contains(&c) {
                continue;
            }
            let col = self.struct_at(c, 0);
            let cflag = self.int_of(&col, "flag", 0);
            // COLLECTION_HIDE_VIEWPORT (1 << 0), COLLECTION_HIDE_RENDER (1 << 3)
            if c != master && (cflag & 1 != 0 || cflag & 8 != 0) {
                continue;
            }
            let mut go = self.block_of(self.ptr_of(&self.sub(&col, "gobject"), "first"), None);
            for _ in 0..100000 {
                let Some(g) = go else { break };
                let co = self.struct_at(g, 0);
                if let Some(ob) = self.block_of(self.ptr_of(&co, "ob"), None) {
                    found.insert(ob);
                }
                go = self.block_of(self.ptr_of(&co, "next"), None);
            }
            let mut ch = self.block_of(self.ptr_of(&self.sub(&col, "children"), "first"), None);
            for _ in 0..10000 {
                let Some(h) = ch else { break };
                let cc = self.struct_at(h, 0);
                if let Some(sub) = self.block_of(self.ptr_of(&cc, "collection"), None) {
                    todo.push(sub);
                }
                ch = self.block_of(self.ptr_of(&cc, "next"), None);
            }
        }
        if found.is_empty() { None } else { Some(found) }
    }

    // ------------------------------------------------------------ meshes

    fn layers(&self, me: &View, keys: &[&str], ctx: Option<usize>) -> Vec<Layer> {
        let mut o = Vec::new();
        let Some(key) = self.first(me, keys) else { return o };
        let cd = self.sub(me, &key);
        let n = self.int_of(&cd, "totlayer", 0).max(0) as usize;
        let Some(lb) = self.block_of(self.ptr_of(&cd, "layers"), ctx) else { return o };
        for i in 0..n.min(4096) {
            let l = self.struct_at(lb, i);
            if !l.ok {
                break;
            }
            o.push(Layer { layer_type: self.int_of(&l, "type", -1), name: self.str_of(&l, "name"), data: self.ptr_of(&l, "data") });
        }
        o
    }

    fn extract_poly_and_mats(&mut self, bi: usize, ob: &View, ob_ctx: Option<usize>) -> Option<(Poly, Vec<BlendMat>)> {
        let me = self.struct_at(bi, 0);
        if !me.ok {
            return None;
        }
        let counts_of = |slf: &Self, keys: &[&str]| -> usize {
            slf.first(&me, keys).map(|k| slf.int_of(&me, &k, 0).max(0) as usize).unwrap_or(0)
        };
        let nv = counts_of(self, &["verts_num", "totvert"]);
        let nf = counts_of(self, &["faces_num", "totpoly"]);
        let nl = counts_of(self, &["corners_num", "totloop"]);
        if nv == 0 || nf == 0 || nl == 0 || nv > MAX_MESH_ELEMS || nf > MAX_MESH_ELEMS || nl > MAX_MESH_ELEMS {
            return None;
        }
        let ctx = Some(bi);
        let vl = self.layers(&me, &["vert_data", "vdata"], ctx);
        let fl = self.layers(&me, &["face_data", "pdata"], ctx);
        let ll = self.layers(&me, &["corner_data", "ldata"], ctx);
        let find = find_layer;
        // Positions.
        let mut pos = vec![0f32; nv * 3];
        if let Some(layer) = find(&vl, CD_PROP_FLOAT3, "position") {
            if let Some(pb) = self.block_of(layer.data, ctx) {
                let o = self.blocks[pb].off;
                for (i, x) in pos.iter_mut().enumerate() {
                    *x = self.f32(o + i * 4);
                }
            }
        } else {
            let mut mv = self.block_of(self.ptr_of(&me, "mvert"), ctx);
            if mv.is_none() {
                mv = find(&vl, CD_MVERT, "").and_then(|l| self.block_of(l.data, ctx));
            }
            let mv = mv?;
            let mv_bl = &self.blocks[mv];
            if let Some(&def) = self.sdna_def.get(mv_bl.sdna).filter(|&&d| d < self.defs.len()) {
                let stride = self.defs[def].size;
                if let Some(co_f) = self.defs[def].fields.get("co").filter(|f| f.prim == Prim::Float && f.size >= 12) {
                    let co_off = co_f.off;
                    let base = mv_bl.off;
                    for i in 0..nv {
                        let st_off = base + i.saturating_mul(stride);
                        if st_off + stride > self.b.len() {
                            break;
                        }
                        let o = st_off + co_off;
                        pos[i * 3] = self.f32(o);
                        pos[i * 3 + 1] = self.f32(o + 4);
                        pos[i * 3 + 2] = self.f32(o + 8);
                    }
                }
            }
        }
        // Faces: offsets into the corners.
        let mut starts = vec![0i64; nf];
        let mut counts = vec![0i64; nf];
        let mut mat_of = vec![0i64; nf];
        let mut smooth = vec![false; nf];
        if let Some(off_b) = self.block_of(self.ptr_of(&me, "poly_offset_indices"), ctx) {
            let o = self.blocks[off_b].off;
            for i in 0..nf {
                starts[i] = self.s32(o + i * 4) as i64;
                counts[i] = self.s32(o + (i + 1) * 4) as i64 - starts[i];
            }
            if let Some(mil) = find(&fl, CD_PROP_INT32, "material_index") {
                if let Some(mb) = self.block_of(mil.data, ctx) {
                    let mb_off = self.blocks[mb].off;
                    for (i, m) in mat_of.iter_mut().enumerate() {
                        *m = self.s32(mb_off + i * 4) as i64;
                    }
                }
            }
            let sharp = find(&fl, CD_PROP_BOOL, "sharp_face").and_then(|l| self.block_of(l.data, ctx));
            if let Some(sb) = sharp {
                let sb_off = self.blocks[sb].off;
                for (i, s) in smooth.iter_mut().enumerate() {
                    *s = self.b.get(sb_off + i).copied().unwrap_or(1) == 0;
                }
            } else {
                smooth.fill(true);
            }
        } else {
            let mut mp = self.block_of(self.ptr_of(&me, "mpoly"), ctx);
            if mp.is_none() {
                mp = find(&fl, CD_MPOLY, "").and_then(|l| self.block_of(l.data, ctx));
            }
            let mp = mp?;
            let mp_bl = &self.blocks[mp];
            if let Some(&def) = self.sdna_def.get(mp_bl.sdna).filter(|&&d| d < self.defs.len()) {
                let stride = self.defs[def].size;
                let base = mp_bl.off;
                let f_ls = self.defs[def].fields.get("loopstart");
                let f_tl = self.defs[def].fields.get("totloop");
                let f_mn = self.defs[def].fields.get("mat_nr");
                let f_fl = self.defs[def].fields.get("flag");
                for i in 0..nf {
                    let st_off = base + i.saturating_mul(stride);
                    if st_off + stride > self.b.len() {
                        break;
                    }
                    starts[i] = self.read_field_int(st_off, f_ls, 0);
                    counts[i] = self.read_field_int(st_off, f_tl, 0);
                    mat_of[i] = self.read_field_int(st_off, f_mn, 0);
                    smooth[i] = self.read_field_int(st_off, f_fl, 0) & 1 != 0;
                }
            }
        }
        // Corners -> vertex.
        let mut corner_vert = vec![0i64; nl];
        if let Some(cv) = find(&ll, CD_PROP_INT32, ".corner_vert").and_then(|l| self.block_of(l.data, ctx)) {
            let cv_off = self.blocks[cv].off;
            for (i, c) in corner_vert.iter_mut().enumerate() {
                *c = self.s32(cv_off + i * 4) as i64;
            }
        } else {
            let mut ml = self.block_of(self.ptr_of(&me, "mloop"), ctx);
            if ml.is_none() {
                ml = find(&ll, CD_MLOOP, "").and_then(|l| self.block_of(l.data, ctx));
            }
            let ml = ml?;
            let ml_bl = &self.blocks[ml];
            if let Some(&def) = self.sdna_def.get(ml_bl.sdna).filter(|&&d| d < self.defs.len()) {
                let stride = self.defs[def].size;
                let base = ml_bl.off;
                let f_v = self.defs[def].fields.get("v");
                for (i, c) in corner_vert.iter_mut().enumerate() {
                    let st_off = base + i.saturating_mul(stride);
                    if st_off + stride > self.b.len() {
                        break;
                    }
                    *c = self.read_field_int(st_off, f_v, 0);
                }
            }
        }
        // UVs (first map).
        let mut uv = None;
        if let Some(ul) = ll.iter().find(|l| l.layer_type == CD_PROP_FLOAT2 && !l.name.starts_with('.')) {
            if let Some(ub) = self.block_of(ul.data, ctx) {
                let ub_off = self.blocks[ub].off;
                let mut u = vec![0f32; nl * 2];
                for (i, x) in u.iter_mut().enumerate() {
                    *x = self.f32(ub_off + i * 4);
                }
                uv = Some(u);
            }
        } else if let Some(lub) = find(&ll, CD_MLOOPUV, "").and_then(|l| self.block_of(l.data, ctx)) {
            let mut u = vec![0f32; nl * 2];
            let lub_bl = &self.blocks[lub];
            if let Some(&def) = self.sdna_def.get(lub_bl.sdna).filter(|&&d| d < self.defs.len()) {
                let stride = self.defs[def].size;
                if let Some(uv_f) = self.defs[def].fields.get("uv").filter(|f| f.prim == Prim::Float && f.size >= 8) {
                    let uv_off = uv_f.off;
                    let base = lub_bl.off;
                    for i in 0..nl {
                        let st_off = base + i.saturating_mul(stride);
                        if st_off + stride > self.b.len() {
                            break;
                        }
                        let o = st_off + uv_off;
                        u[i * 2] = self.f32(o);
                        u[i * 2 + 1] = self.f32(o + 4);
                    }
                }
            }
            uv = Some(u);
        }
        // Modifiers that change the shape the most (read with the object block).
        let mut poly = Poly { pos, uv, starts, counts, corner: corner_vert, mat: mat_of, smooth };
        self.apply_modifiers(ob, ob_ctx, &mut poly);
        // Materials of the mesh.
        let totcol = self.int_of(&me, "totcol", 0).max(0) as usize;
        let mat_arr = self.block_of(self.ptr_of(&me, "mat"), ctx);
        let mut mats = Vec::with_capacity(totcol.min(4096));
        for i in 0..totcol.min(4096) {
            let mp = mat_arr.map(|a| self.ptr_at(self.blocks[a].off + i * self.ptr)).unwrap_or(0);
            mats.push(self.material(self.block_of(mp, ctx)));
        }
        Some((poly, mats))
    }

    fn mesh_data(&mut self, bi: usize, m: &Mat4, ob: &View, ob_ctx: Option<usize>) -> Vec<BlendMesh> {
        let Some((mut poly, mats)) = self.extract_poly_and_mats(bi, ob, ob_ctx) else {
            return Vec::new();
        };
        // Blender space is the scene space; a mirrored object reverses faces.
        let flip = m.determinant() < 0.0;
        let mut by_mat: Vec<Vec<usize>> = vec![Vec::new(); mats.len().max(1)];
        let nlf = poly.corner.len() as i64;
        let nvp = poly.pos.len() / 3;
        for i in 0..poly.starts.len() {
            let mi = if mats.is_empty() { 0 } else { poly.mat[i].clamp(0, mats.len() as i64 - 1) as usize };
            let (s, n) = (poly.starts[i], poly.counts[i]);
            if s < 0 || n < 3 || s + n > nlf {
                continue;
            }
            if !(0..n).all(|k| poly.corner[(s + k) as usize] >= 0 && (poly.corner[(s + k) as usize] as usize) < nvp) {
                continue;
            }
            by_mat[mi].push(i);
        }
        let smooth_n = poly.smooth.iter().filter(|&&s| s).count();
        let smooth = smooth_n * 2 >= poly.starts.len().max(1);
        let multi = by_mat.iter().filter(|f| !f.is_empty()).count() > 1;
        let mut out = Vec::new();
        let mut remap = vec![u32::MAX; nvp];
        let mut touched: Vec<usize> = Vec::new();
        for (mi, faces) in by_mat.into_iter().enumerate() {
            if faces.is_empty() {
                continue;
            }
            let mut mesh = Mesh {
                verts: Vec::with_capacity(nvp.min(faces.len() * 4)),
                faces: Vec::with_capacity(faces.len()),
                smooth,
                ..Default::default()
            };
            for fi in faces {
                let (s, n) = (poly.starts[fi] as usize, poly.counts[fi] as usize);
                let mut f = Vec::with_capacity(n);
                let mut push_corner = |vi: usize| {
                    let slot = &mut remap[vi];
                    let li = if *slot != u32::MAX {
                        *slot
                    } else {
                        let id = mesh.verts.len() as u32;
                        mesh.verts.push(Vec3::new(poly.pos[vi * 3], poly.pos[vi * 3 + 1], poly.pos[vi * 3 + 2]));
                        *slot = id;
                        touched.push(vi);
                        id
                    };
                    f.push(li);
                };
                if flip {
                    for k in (0..n).rev() {
                        push_corner(poly.corner[s + k] as usize);
                    }
                } else {
                    for k in 0..n {
                        push_corner(poly.corner[s + k] as usize);
                    }
                }
                mesh.faces.push(f);
            }
            for &vi in &touched {
                remap[vi] = u32::MAX;
            }
            touched.clear();
            let (name, color) = if multi {
                let bm = &mats[mi];
                (format!(" [{}]", bm.name), bm.color)
            } else if mats.is_empty() {
                (String::new(), [0.8, 0.8, 0.8, 1.0])
            } else {
                (String::new(), mats[mi].color)
            };
            let uvs = if multi { poly.uv.clone() } else { poly.uv.take() };
            out.push(BlendMesh { name, mesh, matrix: *m, color, uvs });
        }
        out
    }

    /// Build a single merged `Mesh` for one Blender object, preserving per-face
    /// material slot indices (`MPoly::mat_nr` / `material_index`) in
    /// `Mesh::face_materials` and returning the merged mesh with its materials.
    fn mesh_data_merged(&mut self, bi: usize, m: &Mat4, ob: &View, ob_ctx: Option<usize>) -> Option<MergedBlendMesh> {
        let (poly, mats) = self.extract_poly_and_mats(bi, ob, ob_ctx)?;
        let flip = m.determinant() < 0.0;
        let nlf = poly.corner.len() as i64;
        let nvp = poly.pos.len() / 3;
        let mut valid_faces: Vec<(usize, usize)> = Vec::with_capacity(poly.starts.len());
        let mut used_slots: BTreeSet<usize> = BTreeSet::new();
        for i in 0..poly.starts.len() {
            let mi = if mats.is_empty() { 0 } else { poly.mat[i].clamp(0, mats.len() as i64 - 1) as usize };
            let (s, n) = (poly.starts[i], poly.counts[i]);
            if s < 0 || n < 3 || s + n > nlf {
                continue;
            }
            if !(0..n).all(|k| poly.corner[(s + k) as usize] >= 0 && (poly.corner[(s + k) as usize] as usize) < nvp) {
                continue;
            }
            valid_faces.push((i, mi));
            used_slots.insert(mi);
        }
        if valid_faces.is_empty() {
            return None;
        }
        let ordered_slots: Vec<usize> = used_slots.into_iter().collect();
        let slot_remap: HashMap<usize, u16> = ordered_slots
            .iter()
            .enumerate()
            .map(|(local, &raw)| (raw, local.min(u16::MAX as usize) as u16))
            .collect();
        let multi = ordered_slots.len() > 1;
        let smooth_n = poly.smooth.iter().filter(|&&s| s).count();
        let smooth = smooth_n * 2 >= poly.starts.len().max(1);
        let has_uvs = poly.uv.as_ref().is_some_and(|u| u.len() >= poly.corner.len() * 2);

        let mut mesh = Mesh {
            verts: Vec::with_capacity(nvp.min(valid_faces.len() * 4)),
            faces: Vec::with_capacity(valid_faces.len()),
            uvs: if has_uvs { Vec::with_capacity(valid_faces.len()) } else { Vec::new() },
            face_materials: if multi { Vec::with_capacity(valid_faces.len()) } else { Vec::new() },
            smooth,
            ..Default::default()
        };
        let mut remap = vec![u32::MAX; nvp];
        for (fi, raw_mi) in valid_faces {
            let (s, n) = (poly.starts[fi] as usize, poly.counts[fi] as usize);
            let mut f = Vec::with_capacity(n);
            let mut fuv = if has_uvs { Vec::with_capacity(n) } else { Vec::new() };
            let mut push_corner = |ci: usize| {
                let vi = poly.corner[ci] as usize;
                let slot = &mut remap[vi];
                let li = if *slot != u32::MAX {
                    *slot
                } else {
                    let id = mesh.verts.len() as u32;
                    mesh.verts.push(Vec3::new(poly.pos[vi * 3], poly.pos[vi * 3 + 1], poly.pos[vi * 3 + 2]));
                    *slot = id;
                    id
                };
                f.push(li);
                if has_uvs {
                    let u = poly.uv.as_deref().unwrap();
                    fuv.push(Vec2::new(u[ci * 2], u[ci * 2 + 1]));
                }
            };
            if flip {
                for k in (0..n).rev() {
                    push_corner(s + k);
                }
            } else {
                for k in 0..n {
                    push_corner(s + k);
                }
            }
            mesh.faces.push(f);
            if has_uvs {
                mesh.uvs.push(fuv);
            }
            if multi {
                mesh.face_materials.push(slot_remap.get(&raw_mi).copied().unwrap_or(0));
            }
        }
        if multi {
            mesh.compact_face_materials();
        }
        let mut slot_iter = ordered_slots.into_iter();
        let (color, material) = match slot_iter.next().and_then(|s| mats.get(s)) {
            Some(bm) => (Some(bm.color), Some(blend_mat_to_material(bm))),
            None => (Some([0.8, 0.8, 0.8, 1.0]), None),
        };
        let extra_materials: Vec<crate::scene::Material> = slot_iter
            .map(|s| mats.get(s).map(blend_mat_to_material).unwrap_or_default())
            .collect();
        Some(MergedBlendMesh { mesh, color, material, extra_materials })
    }

    // ------------------------------------------------------------ modifiers

    fn apply_modifiers(&self, ob: &View, ctx: Option<usize>, p: &mut Poly) {
        let mut md = self.block_of(self.ptr_of(&self.sub(ob, "modifiers"), "first"), ctx);
        for _ in 0..64 {
            let Some(mb) = md else { break };
            let mo = self.struct_at(mb, 0);
            let head = self.sub(&mo, "modifier");
            let mode = self.int_of(&head, "mode", 3);
            let on = mode & 2 != 0 || mode & 1 != 0; // render or viewport
            if on && Some(mo.def) == self.mirror_name && self.ptr_of(&mo, "mirror_ob") == 0 {
                Self::mirror_poly(p, self.int_of(&mo, "flag", 8) as i32, self.float_of(&mo, "tolerance", 0.001));
            } else if on && Some(mo.def) == self.array_name && self.int_of(&mo, "fit_type", 0) == 0 {
                let flags = self.int_of(&mo, "offset_type", 2);
                let cst = self.floats_of(&mo, "offset");
                let rel = self.floats_of(&mo, "scale");
                Self::array_copies(
                    p,
                    self.int_of(&mo, "count", 2) as usize,
                    if flags & 1 != 0 && cst.len() >= 3 { Some([cst[0], cst[1], cst[2]]) } else { None },
                    if flags & 2 != 0 && rel.len() >= 3 { Some([rel[0], rel[1], rel[2]]) } else { None },
                );
            } else if on && Some(mo.def) == self.subsurf_name {
                let lv = self.int_of(&mo, "levels", 1).max(self.int_of(&mo, "renderLevels", 1));
                let simple = self.int_of(&mo, "subdivType", 0) == 1;
                for _ in 0..lv.clamp(0, 3) {
                    if p.corner.len() * 4 > 1_500_000 {
                        break; // keep imports fast
                    }
                    Self::subdivide(p, simple);
                }
            }
            md = self.block_of(self.ptr_of(&head, "next"), ctx);
        }
    }

    /// Corner indices in range (a corrupt file skips the modifier).
    fn poly_ok(p: &Poly) -> bool {
        if p.pos.len() / 3 > MAX_MESH_ELEMS || p.corner.len() > MAX_MESH_ELEMS || p.starts.len() > MAX_MESH_ELEMS {
            return false;
        }
        if p.starts.len() != p.counts.len() || p.starts.len() != p.mat.len() || p.starts.len() != p.smooth.len() {
            return false;
        }
        if p.uv.as_ref().is_some_and(|uv| uv.len() != p.corner.len() * 2) {
            return false;
        }
        let (nv, nl) = (p.pos.len() / 3, p.corner.len() as i64);
        p.starts.iter().zip(&p.counts).all(|(&s, &n)| s >= 0 && n >= 0 && s + n <= nl)
            && p.corner.iter().all(|&c| c >= 0 && (c as usize) < nv)
    }

    /// Array modifier (fixed count): copies moved by a constant and/or a
    /// relative offset (times the mesh's size).
    fn array_copies(p: &mut Poly, mut count: usize, constant: Option<[f32; 3]>, relative: Option<[f32; 3]>) {
        if !Self::poly_ok(p) {
            return;
        }
        let nv = p.pos.len() / 3;
        let (nf, nl) = (p.starts.len(), p.corner.len());
        if count <= 1 || nv == 0 {
            return;
        }
        count = count.min((2_000_000 / nl.max(1)).max(1));
        if nv * count > 16_000_000 {
            return;
        }
        let mut min = [f32::MAX; 3];
        let mut max = [f32::MIN; 3];
        for v in 0..nv {
            for c in 0..3 {
                min[c] = min[c].min(p.pos[v * 3 + c]);
                max[c] = max[c].max(p.pos[v * 3 + c]);
            }
        }
        let mut step = [0f32; 3];
        for c in 0..3 {
            step[c] = constant.map(|k| k[c]).unwrap_or(0.0) + relative.map(|r| r[c] * (max[c] - min[c])).unwrap_or(0.0);
        }
        let mut pos = vec![0f32; nv * 3 * count];
        let (mut starts, mut counts, mut mat, mut smooth) = (vec![0i64; nf * count], vec![0i64; nf * count], vec![0i64; nf * count], vec![false; nf * count]);
        let mut corner = vec![0i64; nl * count];
        let mut uv = p.uv.as_ref().map(|_| vec![0f32; nl * 2 * count]);
        for k in 0..count {
            for v in 0..nv {
                for c in 0..3 {
                    pos[(k * nv + v) * 3 + c] = p.pos[v * 3 + c] + step[c] * k as f32;
                }
            }
            for f in 0..nf {
                starts[k * nf + f] = p.starts[f] + k as i64 * nl as i64;
                counts[k * nf + f] = p.counts[f];
                mat[k * nf + f] = p.mat[f];
                smooth[k * nf + f] = p.smooth[f];
            }
            for l in 0..nl {
                corner[k * nl + l] = p.corner[l] + k as i64 * nv as i64;
            }
            if let (Some(dst), Some(src)) = (uv.as_mut(), p.uv.as_ref()) {
                dst[k * nl * 2..(k + 1) * nl * 2].copy_from_slice(src);
            }
        }
        *p = Poly { pos, uv, starts, counts, corner, mat, smooth };
    }

    /// Mirror modifier: copies mirrored on each chosen axis, the vertices
    /// on the mirror plane merged.
    fn mirror_poly(p: &mut Poly, flag: i32, tol: f32) {
        if !Self::poly_ok(p) || p.corner.len() > 8_000_000 {
            return;
        }
        let merge = flag & (1 << 7) == 0;
        for axis in 0..3 {
            if flag & (1 << (3 + axis)) == 0 {
                continue;
            }
            let (nv, nf, nl) = (p.pos.len() / 3, p.starts.len(), p.corner.len());
            let mut pos = p.pos.clone();
            let mut map = vec![0i64; nv];
            for (v, m) in map.iter_mut().enumerate() {
                let c = p.pos[v * 3 + axis];
                if merge && c.abs() <= tol.max(1e-6) {
                    *m = v as i64;
                    continue;
                }
                *m = (pos.len() / 3) as i64;
                pos.extend([p.pos[v * 3], p.pos[v * 3 + 1], p.pos[v * 3 + 2]]);
                let last = pos.len() - 3 + axis;
                pos[last] = -c;
            }
            let (mut starts, mut counts, mut mat, mut smooth) = (vec![0i64; nf * 2], vec![0i64; nf * 2], vec![0i64; nf * 2], vec![false; nf * 2]);
            let mut corner = vec![0i64; nl * 2];
            let mut uv = p.uv.as_ref().map(|_| vec![0f32; nl * 4]);
            starts[..nf].copy_from_slice(&p.starts);
            counts[..nf].copy_from_slice(&p.counts);
            corner[..nl].copy_from_slice(&p.corner);
            mat[..nf].copy_from_slice(&p.mat);
            smooth[..nf].copy_from_slice(&p.smooth);
            if let (Some(dst), Some(src)) = (uv.as_mut(), p.uv.as_ref()) {
                dst[..nl * 2].copy_from_slice(src);
            }
            let mut at = nl;
            for f in 0..nf {
                let (n, s) = (p.counts[f] as usize, p.starts[f] as usize);
                starts[nf + f] = at as i64;
                counts[nf + f] = p.counts[f];
                mat[nf + f] = p.mat[f];
                smooth[nf + f] = p.smooth[f];
                // Reversed so the copy faces outwards.
                for k in 0..n {
                    let src = s + (n - k) % n;
                    corner[at + k] = map[p.corner[src] as usize];
                    if let (Some(dst), Some(suv)) = (uv.as_mut(), p.uv.as_ref()) {
                        dst[(at + k) * 2..(at + k) * 2 + 2].copy_from_slice(&suv[src * 2..src * 2 + 2]);
                    }
                }
                at += n;
            }
            *p = Poly { pos, uv, starts, counts, corner, mat, smooth };
        }
    }

    /// One level of Catmull-Clark (or simple) subdivision; UVs are split
    /// linearly.
    fn subdivide(p: &mut Poly, simple: bool) {
        if !Self::poly_ok(p) {
            return;
        }
        let (nv, nf) = (p.pos.len() / 3, p.starts.len());
        let mut edges: super::FastMap<i64, usize> = super::FastMap::with_capacity_and_hasher(nf * 2, Default::default());
        let (mut e_a, mut e_b, mut e_faces) = (Vec::with_capacity(nf * 2), Vec::with_capacity(nf * 2), Vec::with_capacity(nf * 2));
        let mut e_sum = Vec::with_capacity(nf * 2);
        let mut fp = vec![0f32; nf * 3];
        for f in 0..nf {
            let (n, s) = (p.counts[f] as usize, p.starts[f] as usize);
            let (mut x, mut y, mut z) = (0f32, 0f32, 0f32);
            for k in 0..n {
                let v = p.corner[s + k] as usize;
                x += p.pos[v * 3];
                y += p.pos[v * 3 + 1];
                z += p.pos[v * 3 + 2];
            }
            fp[f * 3..f * 3 + 3].copy_from_slice(&[x / n as f32, y / n as f32, z / n as f32]);
            for k in 0..n {
                let (a, b) = (p.corner[s + k], p.corner[s + (k + 1) % n]);
                let key = if a < b { a << 32 | b } else { b << 32 | a };
                let e = *edges.entry(key).or_insert_with(|| {
                    e_a.push(a as usize);
                    e_b.push(b as usize);
                    e_faces.push(0);
                    e_sum.push([0f32; 3]);
                    e_a.len() - 1
                });
                e_faces[e] += 1;
                e_sum[e][0] += fp[f * 3];
                e_sum[e][1] += fp[f * 3 + 1];
                e_sum[e][2] += fp[f * 3 + 2];
            }
        }
        let ne = e_a.len();
        let mut ep = vec![0f32; ne * 3];
        for e in 0..ne {
            for c in 0..3 {
                let mid = (p.pos[e_a[e] * 3 + c] + p.pos[e_b[e] * 3 + c]) * 0.5;
                ep[e * 3 + c] = if simple || e_faces[e] != 2 {
                    mid
                } else {
                    (p.pos[e_a[e] * 3 + c] + p.pos[e_b[e] * 3 + c] + e_sum[e][c] / e_faces[e] as f32 * 2.0) / 4.0
                };
            }
        }
        let mut vp = p.pos.clone();
        if !simple {
            let (mut f_sum, mut f_cnt) = (vec![0f32; nv * 3], vec![0i32; nv]);
            let (mut r_sum, mut r_cnt) = (vec![0f32; nv * 3], vec![0i32; nv]);
            let (mut b_sum, mut b_cnt) = (vec![0f32; nv * 3], vec![0i32; nv]);
            for f in 0..nf {
                for k in 0..p.counts[f] as usize {
                    let v = p.corner[p.starts[f] as usize + k] as usize;
                    f_sum[v * 3..v * 3 + 3].iter_mut().zip(&fp[f * 3..f * 3 + 3]).for_each(|(a, b)| *a += *b);
                    f_cnt[v] += 1;
                }
            }
            for e in 0..ne {
                for &v in &[e_a[e], e_b[e]] {
                    for c in 0..3 {
                        let mid = (p.pos[e_a[e] * 3 + c] + p.pos[e_b[e] * 3 + c]) * 0.5;
                        r_sum[v * 3 + c] += mid;
                        if e_faces[e] == 1 {
                            b_sum[v * 3 + c] += mid;
                        }
                    }
                    r_cnt[v] += 1;
                    if e_faces[e] == 1 {
                        b_cnt[v] += 1;
                    }
                }
            }
            for v in 0..nv {
                if f_cnt[v] == 0 {
                    continue;
                }
                for c in 0..3 {
                    let pv = p.pos[v * 3 + c];
                    if b_cnt[v] >= 2 {
                        vp[v * 3 + c] = (b_sum[v * 3 + c] / b_cnt[v] as f32 + pv) * 0.5;
                    } else if b_cnt[v] == 0 && f_cnt[v] >= 3 {
                        let n = f_cnt[v] as f32;
                        vp[v * 3 + c] = (f_sum[v * 3 + c] / n + 2.0 * r_sum[v * 3 + c] / r_cnt[v] as f32 + (n - 3.0) * pv) / n;
                    }
                }
            }
        }
        // New mesh: vertices = vertex points + edge points + face points.
        let mut pos = vec![0f32; (nv + ne + nf) * 3];
        pos[..nv * 3].copy_from_slice(&vp);
        pos[nv * 3..(nv + ne) * 3].copy_from_slice(&ep);
        pos[(nv + ne) * 3..].copy_from_slice(&fp);
        let total: usize = p.counts.iter().map(|&c| c as usize).sum();
        if total > 4_000_000 {
            return;
        }
        let (mut starts, mut counts, mut mat, mut smooth) = (vec![0i64; total], vec![0i64; total], vec![0i64; total], vec![false; total]);
        let mut corner = vec![0i64; total * 4];
        let mut uv = p.uv.as_ref().map(|_| vec![0f32; total * 8]);
        let mut q = 0;
        for f in 0..nf {
            let (n, s) = (p.counts[f] as usize, p.starts[f] as usize);
            let (mut cu, mut cv) = (0f32, 0f32);
            if let Some(src) = p.uv.as_ref() {
                for k in 0..n {
                    cu += src[(s + k) * 2];
                    cv += src[(s + k) * 2 + 1];
                }
                cu /= n as f32;
                cv /= n as f32;
            }
            for k in 0..n {
                let (prev, next) = ((k + n - 1) % n, (k + 1) % n);
                let v = p.corner[s + k];
                let key_n = {
                    let (a, b) = (v, p.corner[s + next]);
                    if a < b { a << 32 | b } else { b << 32 | a }
                };
                let key_p = {
                    let (a, b) = (p.corner[s + prev], v);
                    if a < b { a << 32 | b } else { b << 32 | a }
                };
                let (e_next, e_prev) = (edges[&key_n], edges[&key_p]);
                starts[q] = q as i64 * 4;
                counts[q] = 4;
                mat[q] = p.mat[f];
                smooth[q] = p.smooth[f];
                corner[q * 4..q * 4 + 4].copy_from_slice(&[v, (nv + e_next) as i64, (nv + ne + f) as i64, (nv + e_prev) as i64]);
                if let (Some(dst), Some(src)) = (uv.as_mut(), p.uv.as_ref()) {
                    let (u0, v0) = (src[(s + k) * 2], src[(s + k) * 2 + 1]);
                    let (un, vn) = (src[(s + next) * 2], src[(s + next) * 2 + 1]);
                    let (up, vp_) = (src[(s + prev) * 2], src[(s + prev) * 2 + 1]);
                    dst[q * 8..q * 8 + 8].copy_from_slice(&[u0, v0, (u0 + un) * 0.5, (v0 + vn) * 0.5, cu, cv, (u0 + up) * 0.5, (v0 + vp_) * 0.5]);
                }
                q += 1;
            }
        }
        *p = Poly { pos, uv, starts, counts, corner, mat, smooth };
    }

    // ------------------------------------------------------------ materials

    fn lin(c: f32) -> f32 {
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    }

    fn material(&mut self, bi: Option<usize>) -> BlendMat {
        let none = || BlendMat { name: "Material".into(), color: [0.8, 0.8, 0.8, 1.0], roughness: 0.5, metallic: 0.0, image: None };
        let Some(bi) = bi else { return none() };
        if let Some(m) = self.mat_cache.get(&bi) {
            return m.clone();
        }
        let ma = self.struct_at(bi, 0);
        if !ma.ok {
            return none();
        }
        // Blender's viewport colour (r, g, b) is the base colour in sRGB.
        let mut color = [Self::lin(self.float_of(&ma, "r", 0.8)), Self::lin(self.float_of(&ma, "g", 0.8)), Self::lin(self.float_of(&ma, "b", 0.8)), self.float_of(&ma, "a", 1.0)];
        let (mut roughness, mut metallic) = (self.float_of(&ma, "roughness", 0.5), self.float_of(&ma, "metallic", 0.0));
        // The node material's own values (Principled BSDF) rather than the
        // viewport colour, which is often left white.
        if let Some((base, rough, metal)) = self.principled(&ma, Some(bi)) {
            if let Some(bc) = base {
                color = bc;
            }
            if rough >= 0.0 {
                roughness = rough;
            }
            if metal >= 0.0 {
                metallic = metal;
            }
        }
        let mut image = None;
        if let Some((img_data, img_name)) = self.material_image(&ma, Some(bi)) {
            image = Some(BlendImage { name: img_name, data: img_data });
            color = [1.0, 1.0, 1.0, color[3]];
        }
        let mat = BlendMat { name: self.id_name(&ma), color, roughness, metallic, image };
        self.mat_cache.insert(bi, mat.clone());
        mat
    }

    /// Base Color of the material's Principled BSDF node (socket default
    /// values, already linear), with roughness and metallic.
    fn principled(&self, ma: &View, ctx: Option<usize>) -> Option<(Option<[f32; 4]>, f32, f32)> {
        let nt = self.block_of(self.ptr_of(ma, "nodetree"), ctx)?;
        let tree = self.struct_at(nt, 0);
        let mut nb = self.block_of(self.ptr_of(&self.sub(&tree, "nodes"), "first"), ctx);
        for _ in 0..1000 {
            let b = nb?;
            let node = self.struct_at(b, 0);
            if self.str_of(&node, "idname") == "ShaderNodeBsdfPrincipled" {
                let (mut color, mut rough, mut metal) = (None, -1.0f32, -1.0f32);
                let mut sb = self.block_of(self.ptr_of(&self.sub(&node, "inputs"), "first"), ctx);
                for _ in 0..200 {
                    let Some(s) = sb else { break };
                    let sock = self.struct_at(s, 0);
                    let mut id = self.str_of(&sock, "identifier");
                    if id.is_empty() {
                        id = self.str_of(&sock, "name");
                    }
                    if let Some(dv) = self.block_of(self.ptr_of(&sock, "default_value"), ctx) {
                        let val = self.floats_of(&self.struct_at(dv, 0), "value");
                        if id == "Base Color" && val.len() >= 4 {
                            color = Some([val[0], val[1], val[2], val[3]]);
                        } else if id == "Roughness" && !val.is_empty() {
                            rough = val[0];
                        } else if id == "Metallic" && !val.is_empty() {
                            metal = val[0];
                        }
                    }
                    sb = self.block_of(self.ptr_of(&sock, "next"), ctx);
                }
                return Some((color, rough, metal));
            }
            nb = self.block_of(self.ptr_of(&node, "next"), ctx);
        }
        None
    }

    /// The image of the first image-texture node of the material.
    fn material_image(&self, ma: &View, ctx: Option<usize>) -> Option<(Vec<u8>, String)> {
        let nt = self.block_of(self.ptr_of(ma, "nodetree"), ctx)?;
        let tree = self.struct_at(nt, 0);
        let nodes = self.sub(&tree, "nodes");
        let mut nb = self.block_of(self.ptr_of(&nodes, "first"), ctx);
        for _ in 0..1000 {
            let b = nb?;
            let node = self.struct_at(b, 0);
            if self.str_of(&node, "idname") == "ShaderNodeTexImage" {
                if let Some(ib) = self.block_of(self.ptr_of(&node, "id"), ctx) {
                    if let Some(img) = self.image(&self.struct_at(ib, 0), Some(ib)) {
                        return Some(img);
                    }
                }
            }
            nb = self.block_of(self.ptr_of(&node, "next"), ctx);
        }
        None
    }

    fn image(&self, im: &View, ctx: Option<usize>) -> Option<(Vec<u8>, String)> {
        let mut pf = self.block_of(self.ptr_of(im, "packedfile"), ctx);
        if pf.is_none() {
            let lst = self.sub(im, "packedfiles");
            if let Some(first) = self.block_of(self.ptr_of(&lst, "first"), ctx) {
                pf = self.block_of(self.ptr_of(&self.struct_at(first, 0), "packedfile"), ctx);
            }
        }
        if let Some(pf) = pf {
            let pst = self.struct_at(pf, 0);
            let size = self.int_of(&pst, "size", 0).max(0) as usize;
            let db = self.block_of(self.ptr_of(&pst, "data"), ctx)?;
            if size > 0 && self.blocks[db].off + size <= self.b.len() {
                let name = self.str_of(im, "name");
                return Some((self.b[self.blocks[db].off..self.blocks[db].off + size].to_vec(), name));
            }
            return None;
        }
        let mut p = self.str_of(im, "filepath");
        if p.is_empty() {
            p = self.str_of(im, "name");
        }
        let p = p.replace('\\', "/");
        let p = p.strip_prefix("//").unwrap_or(&p);
        let full = self.dir.as_ref().map(|d| d.join(p).to_string_lossy().into_owned()).unwrap_or_default();
        find_image_bytes(self.dir.as_deref(), &full, p).map(|d| (d, p.to_string()))
    }

    // ------------------------------------------------------------ import

    fn import(mut self, name: &str) -> Result<Vec<Imported>, String> {
        // The objects the scene shows; every object block if that fails.
        let shown = self.scene_objects();
        let helpers = self.helper_objects();
        let mut out = Vec::new();
        for bi in 0..self.blocks.len() {
            if !self.blocks[bi].code_eq(b"OB") {
                continue;
            }
            if let Some(shown) = &shown {
                if !shown.contains(&bi) {
                    continue;
                }
            }
            if helpers.contains(&bi) {
                continue;
            }
            let ob = self.struct_at(bi, 0);
            if !ob.ok || self.int_of(&ob, "type", 0) != 1 {
                continue; // OB_MESH
            }
            let Some(me_bi) = self.block_of(self.ptr_of(&ob, "data"), Some(bi)) else { continue };
            // restrictflag: OB_HIDE_VIEWPORT (1), OB_HIDE_RENDER (4);
            // visibility_flag: OB_HIDE_CAMERA (1).
            let restrict = self.int_of(&ob, "restrictflag", 0);
            if restrict & 1 != 0 || restrict & 4 != 0 || self.int_of(&ob, "visibility_flag", 0) & 1 != 0 {
                continue;
            }
            // dt: OB_BOUNDBOX (1), OB_WIRE (2) helpers and cages.
            if matches!(self.int_of(&ob, "dt", 5), 1 | 2) {
                continue;
            }
            let m = self.object_matrix(&ob, Some(bi));
            let oname = self.id_name(&ob);
            for mut bm in self.mesh_data(me_bi, &m, &ob, Some(bi)) {
                bm.name = if bm.name.is_empty() { if oname.is_empty() { name.to_string() } else { oname.clone() } } else { format!("{oname}{}", bm.name) };
                out.push(Imported { name: std::mem::take(&mut bm.name), mesh: std::mem::take(&mut bm.mesh), matrix: bm.matrix, color: Some(bm.color), material: None });
            }
        }
        if out.is_empty() {
            return Err("the .blend has no meshes ATLAS can read (curves, texts and metaballs are not read); in Blender: File → Export → glTF (.glb)".into());
        }
        Ok(out)
    }

    fn import_nodes(mut self, name: &str) -> Result<Vec<ImportNode>, String> {
        let shown = self.scene_objects();
        let helpers = self.helper_objects();
        let mut out = Vec::new();
        for bi in 0..self.blocks.len() {
            if !self.blocks[bi].code_eq(b"OB") {
                continue;
            }
            if let Some(shown) = &shown {
                if !shown.contains(&bi) {
                    continue;
                }
            }
            if helpers.contains(&bi) {
                continue;
            }
            let ob = self.struct_at(bi, 0);
            if !ob.ok || self.int_of(&ob, "type", 0) != 1 {
                continue; // OB_MESH
            }
            let Some(me_bi) = self.block_of(self.ptr_of(&ob, "data"), Some(bi)) else { continue };
            let restrict = self.int_of(&ob, "restrictflag", 0);
            if restrict & 1 != 0 || restrict & 4 != 0 || self.int_of(&ob, "visibility_flag", 0) & 1 != 0 {
                continue;
            }
            if matches!(self.int_of(&ob, "dt", 5), 1 | 2) {
                continue;
            }
            let m = self.object_matrix(&ob, Some(bi));
            let oname = self.id_name(&ob);
            if let Some(merged) = self.mesh_data_merged(me_bi, &m, &ob, Some(bi)) {
                let obj_name = if oname.is_empty() { name.to_string() } else { oname };
                out.push(ImportNode {
                    name: obj_name,
                    kind: ImportKind::Mesh {
                        mesh: merged.mesh,
                        color: merged.color,
                        material: merged.material,
                        extra_materials: merged.extra_materials,
                    },
                    parent: None,
                    matrix: m,
                    action: Default::default(),
                });
            }
        }
        if out.is_empty() {
            return Err("the .blend has no meshes ATLAS can read (curves, texts and metaballs are not read); in Blender: File → Export → glTF (.glb)".into());
        }
        Ok(out)
    }
}

struct MergedBlendMesh {
    mesh: Mesh,
    color: Option<[f32; 4]>,
    material: Option<crate::scene::Material>,
    extra_materials: Vec<crate::scene::Material>,
}

fn blend_mat_to_material(bm: &BlendMat) -> crate::scene::Material {
    let mut mat = crate::scene::Material {
        base_color: bm.color,
        roughness: bm.roughness.clamp(0.0, 1.0),
        metallic: bm.metallic.clamp(0.0, 1.0),
        ..Default::default()
    };
    if let Some(img) = &bm.image {
        let mut slot = crate::texture::TextureSlot::from_path(img.name.clone());
        slot.embed_force(&img.data, crate::texture::mime_for_path(&img.name));
        mat.base_tex = slot;
    }
    mat
}

/// gzip member (what Blender writes) -> raw bytes.
fn gunzip(b: &[u8]) -> Result<Vec<u8>, String> {
    if b.len() < 10 {
        return Err("the compressed .blend is cut off".into());
    }
    let flg = b[3];
    if flg & 0xE0 != 0 {
        return Err("the compressed .blend uses an unknown gzip format".into());
    }
    let mut p = 10;
    if flg & 0x04 != 0 {
        let xlen = b.get(p..p + 2).map(|s| u16::from_le_bytes([s[0], s[1]]) as usize).unwrap_or(0);
        p += 2 + xlen;
    }
    for mask in [0x08, 0x10] {
        if flg & mask != 0 {
            let mut e = p;
            while e < b.len() && b[e] != 0 {
                e += 1;
            }
            p = e + 1;
        }
    }
    if flg & 0x02 != 0 {
        p += 2;
    }
    if p + 8 > b.len() {
        return Err("the compressed .blend is cut off".into());
    }
    miniz_oxide::inflate::decompress_to_vec_with_limit(&b[p..b.len() - 8], DECOMPRESS_LIMIT)
        .map_err(|_| "the compressed .blend is corrupt".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put_i32(b: &mut [u8], o: usize, v: i32) {
        b[o..o + 4].copy_from_slice(&v.to_le_bytes());
    }
    fn put_u64(b: &mut [u8], o: usize, v: u64) {
        b[o..o + 8].copy_from_slice(&v.to_le_bytes());
    }
    fn put_f32(b: &mut [u8], o: usize, v: f32) {
        b[o..o + 4].copy_from_slice(&v.to_le_bytes());
    }
    fn put_str(b: &mut [u8], o: usize, s: &str) {
        b[o..o + s.len()].copy_from_slice(s.as_bytes());
    }

    struct SdnaGen {
        names: Vec<String>,
        types: Vec<(String, usize)>,
        structs: Vec<(usize, Vec<(usize, usize)>)>,
    }

    impl SdnaGen {
        fn name(&mut self, s: &str) -> usize {
            if let Some(i) = self.names.iter().position(|n| n == s) {
                return i;
            }
            self.names.push(s.to_string());
            self.names.len() - 1
        }
        fn typ(&mut self, s: &str, len: usize) -> usize {
            if let Some(i) = self.types.iter().position(|(n, _)| n == s) {
                return i;
            }
            self.types.push((s.to_string(), len));
            self.types.len() - 1
        }
        fn strukt(&mut self, t: usize, fields: &[(usize, usize)]) -> usize {
            self.structs.push((t, fields.to_vec()));
            self.structs.len() - 1
        }
        fn bytes(&self) -> Vec<u8> {
            let mut o = b"SDNA".to_vec();
            let pad = |o: &mut Vec<u8>| {
                while !o.len().is_multiple_of(4) {
                    o.push(0);
                }
            };
            pad(&mut o);
            o.extend(b"NAME");
            o.extend((self.names.len() as u32).to_le_bytes());
            for n in &self.names {
                o.extend(n.as_bytes());
                o.push(0);
            }
            pad(&mut o);
            o.extend(b"TYPE");
            o.extend((self.types.len() as u32).to_le_bytes());
            for (t, _) in &self.types {
                o.extend(t.as_bytes());
                o.push(0);
            }
            pad(&mut o);
            o.extend(b"TLEN");
            for (_, l) in &self.types {
                o.extend((*l as u16).to_le_bytes());
            }
            pad(&mut o);
            o.extend(b"STRC");
            o.extend((self.structs.len() as u32).to_le_bytes());
            for (t, fields) in &self.structs {
                o.extend((*t as u16).to_le_bytes());
                o.extend((fields.len() as u16).to_le_bytes());
                for (ft, fn_) in fields {
                    o.extend((*ft as u16).to_le_bytes());
                    o.extend((*fn_ as u16).to_le_bytes());
                }
            }
            o
        }
    }

    struct FileGen {
        sdna: SdnaGen,
        blocks: Vec<(String, usize, u64, Vec<u8>)>,
    }

    impl FileGen {
        fn block(&mut self, code: &str, sdna: usize, old: u64, data: Vec<u8>) {
            self.blocks.push((code.to_string(), sdna, old, data));
        }
        fn bytes(&self) -> Vec<u8> {
            let mut o = b"BLENDER-v310".to_vec();
            for (code, sdna, old, data) in &self.blocks {
                let mut c = [0u8; 4];
                c[..code.len()].copy_from_slice(&code.as_bytes()[..code.len().min(4)]);
                // Blender pads block data to 4 bytes (counted in the length)
                // so the DNA tags stay aligned.
                let mut data = data.clone();
                while data.len() % 4 != 0 {
                    data.push(0);
                }
                o.extend(c);
                o.extend((data.len() as u32).to_le_bytes());
                o.extend(old.to_le_bytes());
                o.extend((*sdna as u32).to_le_bytes());
                o.extend(1u32.to_le_bytes());
                o.extend(data);
            }
            o.extend(b"ENDB");
            o.extend([0u8; 20]);
            o
        }
    }

    /// DNA shared by the tests. When `extra` is true, Object gains a
    /// `modifiers` field and the modifier/node structs exist.
    fn test_dna(g: &mut FileGen, extra: bool) -> DnaIdx {
        let s = &mut g.sdna;
        let ch = s.typ("char", 1);
        let int = s.typ("int", 4);
        let fl = s.typ("float", 4);
        let void = s.typ("void", 8);
        let id_t = s.typ("ID", 66);
        let ob_t = s.typ("Object", if extra { 178 } else { 162 });
        let me_t = s.typ("Mesh", 126);
        let mv_t = s.typ("MVert", 12);
        let mp_t = s.typ("MPoly", 16);
        let ml_t = s.typ("MLoop", 4);
        let ma_t = s.typ("Material", 98);
        let lb_t = s.typ("ListBase", 16);
        let cd_t = s.typ("CustomData", 12);
        let cl_t = s.typ("CustomDataLayer", 76);
        let mu_t = s.typ("MLoopUV", 8);
        let sc_t = s.typ("Scene", 24);
        let gr_t = s.typ("Collection", 36);
        let co_t = s.typ("CollectionObject", 16);
        let md_t = s.typ("ModifierData", 12);
        let mm_t = s.typ("MirrorModifierData", 28);
        let nt_t = s.typ("bNodeTree", 16);
        let nd_t = s.typ("bNode", 88);
        let sk_t = s.typ("bNodeSocket", 144);
        let sv_t = s.typ("SockVal", 16);
        let names = [
            "name[66]",
            "id",
            "*data",
            "type",
            "restrictflag",
            "visibility_flag",
            "dt",
            "obmat[16]",
            "*parent",
            "modifiers",
            "totvert",
            "totpoly",
            "totloop",
            "*mvert",
            "*mpoly",
            "*mloop",
            "totcol",
            "*mat",
            "ldata",
            "co[3]",
            "loopstart",
            "mat_nr",
            "flag",
            "v",
            "r",
            "g",
            "b",
            "a",
            "roughness",
            "metallic",
            "*nodetree",
            "*first",
            "*last",
            "totlayer",
            "*layers",
            "name[64]",
            "uv[2]",
            "*master_collection",
            "view_layers",
            "gobject",
            "children",
            "*ob",
            "*next",
            "modifier",
            "mode",
            "tolerance",
            "mirror_ob",
            "nodes",
            "idname[64]",
            "inputs",
            "identifier[64]",
            "*default_value",
            "value[4]",
        ];
        let ni: HashMap<String, usize> = names.iter().map(|x| (x.to_string(), s.name(x))).collect();
        let n = |x: &str| ni[x];
        let id = s.strukt(id_t, &[(ch, n("name[66]"))]);
        let mut ob_fields = vec![
            (id_t, n("id")),
            (void, n("*data")),
            (int, n("type")),
            (int, n("restrictflag")),
            (int, n("visibility_flag")),
            (int, n("dt")),
            (fl, n("obmat[16]")),
            (void, n("*parent")),
        ];
        if extra {
            ob_fields.push((lb_t, n("modifiers")));
        }
        let ob = s.strukt(ob_t, &ob_fields);
        let me = s.strukt(
            me_t,
            &[
                (id_t, n("id")),
                (int, n("totvert")),
                (int, n("totpoly")),
                (int, n("totloop")),
                (void, n("*mvert")),
                (void, n("*mpoly")),
                (void, n("*mloop")),
                (int, n("totcol")),
                (void, n("*mat")),
                (cd_t, n("ldata")),
            ],
        );
        let mv = s.strukt(mv_t, &[(fl, n("co[3]"))]);
        let mp = s.strukt(mp_t, &[(int, n("loopstart")), (int, n("totloop")), (int, n("mat_nr")), (int, n("flag"))]);
        let ml = s.strukt(ml_t, &[(int, n("v"))]);
        let ma = s.strukt(
            ma_t,
            &[
                (id_t, n("id")),
                (fl, n("r")),
                (fl, n("g")),
                (fl, n("b")),
                (fl, n("a")),
                (fl, n("roughness")),
                (fl, n("metallic")),
                (void, n("*nodetree")),
            ],
        );
        let lb = s.strukt(lb_t, &[(void, n("*first")), (void, n("*last"))]);
        let cd = s.strukt(cd_t, &[(int, n("totlayer")), (void, n("*layers"))]);
        let cl = s.strukt(cl_t, &[(int, n("type")), (ch, n("name[64]")), (void, n("*data"))]);
        let mu = s.strukt(mu_t, &[(fl, n("uv[2]"))]);
        let sc = s.strukt(sc_t, &[(void, n("*master_collection")), (lb_t, n("view_layers"))]);
        let gr = s.strukt(gr_t, &[(int, n("flag")), (lb_t, n("gobject")), (lb_t, n("children"))]);
        let co = s.strukt(co_t, &[(void, n("*ob")), (void, n("*next"))]);
        let _md = s.strukt(md_t, &[(int, n("mode")), (void, n("*next"))]);
        let mm = s.strukt(mm_t, &[(md_t, n("modifier")), (int, n("flag")), (fl, n("tolerance")), (void, n("mirror_ob"))]);
        let nt = s.strukt(nt_t, &[(lb_t, n("nodes"))]);
        let nd = s.strukt(nd_t, &[(ch, n("idname[64]")), (lb_t, n("inputs")), (void, n("*next"))]);
        let sk = s.strukt(sk_t, &[(ch, n("identifier[64]")), (ch, n("name[64]")), (void, n("*default_value")), (void, n("*next"))]);
        let sv = s.strukt(sv_t, &[(fl, n("value[4]"))]);
        DnaIdx { _id: id, ob, me, mv, mp, ml, ma, _lb: lb, _cd: cd, _cl: cl, _mu: mu, sc, gr, co, _int: int, mm, nt, nd, sk, sv }
    }

    #[allow(dead_code)]
    struct DnaIdx {
        _id: usize,
        ob: usize,
        me: usize,
        mv: usize,
        mp: usize,
        ml: usize,
        ma: usize,
        _lb: usize,
        _cd: usize,
        _cl: usize,
        _mu: usize,
        sc: usize,
        gr: usize,
        co: usize,
        _int: usize,
        mm: usize,
        nt: usize,
        nd: usize,
        sk: usize,
        sv: usize,
    }

    /// Object (162 bytes) + mesh quad + material, with a UV layer.
    fn test_file(scene: bool) -> Vec<u8> {
        let mut g = FileGen { sdna: SdnaGen { names: Vec::new(), types: Vec::new(), structs: Vec::new() }, blocks: Vec::new() };
        let d = test_dna(&mut g, false);
        let mut ob = vec![0u8; 162];
        put_str(&mut ob, 0, "OBCube");
        put_u64(&mut ob, 66, 0x2000);
        put_i32(&mut ob, 74, 1);
        put_i32(&mut ob, 86, 5);
        for i in 0..4 {
            put_f32(&mut ob, 90 + i * 20, 1.0);
        }
        g.block("OB", d.ob, 0x1000, ob);
        let mut ob2 = vec![0u8; 162];
        put_str(&mut ob2, 0, "OBMoved");
        put_u64(&mut ob2, 66, 0x2000);
        put_i32(&mut ob2, 74, 1);
        put_i32(&mut ob2, 86, 5);
        for i in 0..4 {
            put_f32(&mut ob2, 90 + i * 20, 1.0);
        }
        put_f32(&mut ob2, 90 + 48, 1.0);
        put_f32(&mut ob2, 90 + 52, 2.0);
        put_f32(&mut ob2, 90 + 56, 3.0);
        g.block("OB", d.ob, 0x1100, ob2);
        let mut me = vec![0u8; 126];
        put_str(&mut me, 0, "MEQuad");
        put_i32(&mut me, 66, 4);
        put_i32(&mut me, 70, 1);
        put_i32(&mut me, 74, 4);
        put_u64(&mut me, 78, 0x3000);
        put_u64(&mut me, 86, 0x4000);
        put_u64(&mut me, 94, 0x5000);
        put_i32(&mut me, 102, 1);
        put_u64(&mut me, 106, 0x6000);
        put_i32(&mut me, 114, 1);
        put_u64(&mut me, 118, 0x7000);
        g.block("ME", d.me, 0x2000, me);
        let mut mv = vec![0u8; 48];
        for (i, p) in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]].iter().enumerate() {
            for (k, &c) in p.iter().enumerate() {
                put_f32(&mut mv, i * 12 + k * 4, c);
            }
        }
        g.block("DATA", d.mv, 0x3000, mv);
        let mut mp = vec![0u8; 16];
        put_i32(&mut mp, 0, 0);
        put_i32(&mut mp, 4, 4);
        put_i32(&mut mp, 8, 0);
        put_i32(&mut mp, 12, 1);
        g.block("DATA", d.mp, 0x4000, mp);
        let mut ml = vec![0u8; 16];
        for i in 0..4 {
            put_i32(&mut ml, i * 4, i as i32);
        }
        g.block("DATA", d.ml, 0x5000, ml);
        let mut marr = vec![0u8; 8];
        put_u64(&mut marr, 0, 0x8000);
        g.block("DATA", d._int, 0x6000, marr);
        let mut ma = vec![0u8; 98];
        put_str(&mut ma, 0, "MAMat");
        put_f32(&mut ma, 66, 1.0);
        put_f32(&mut ma, 70, 0.0);
        put_f32(&mut ma, 74, 0.0);
        put_f32(&mut ma, 78, 1.0);
        put_f32(&mut ma, 82, 0.5);
        g.block("MA", d.ma, 0x8000, ma);
        let mut cl = vec![0u8; 76];
        put_i32(&mut cl, 0, 16);
        put_str(&mut cl, 4, "UVMap");
        put_u64(&mut cl, 68, 0x9000);
        g.block("DATA", d._cl, 0x7000, cl);
        let mut mu = vec![0u8; 32];
        for (i, t) in [[0.0f32, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]].iter().enumerate() {
            put_f32(&mut mu, i * 8, t[0]);
            put_f32(&mut mu, i * 8 + 4, t[1]);
        }
        g.block("DATA", d._mu, 0x9000, mu);
        if scene {
            let mut sc = vec![0u8; 24];
            put_u64(&mut sc, 0, 0xB000);
            g.block("SC", d.sc, 0xA000, sc);
            let mut gr = vec![0u8; 36];
            put_u64(&mut gr, 4, 0xC000);
            g.block("GR", d.gr, 0xB000, gr);
            let mut co = vec![0u8; 16];
            put_u64(&mut co, 0, 0x1000);
            g.block("DATA", d.co, 0xC000, co);
        }
        let dna = g.sdna.bytes();
        g.block("DNA1", 0, 0, dna);
        g.bytes()
    }

    #[test]
    fn blend_quad_two_objects() {
        let b = test_file(false);
        let out = read(&b, None, "quad").unwrap();
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].name, "Cube");
        assert_eq!(out[0].matrix, Mat4::IDENTITY);
        assert_eq!(out[0].color, Some([1.0, 0.0, 0.0, 1.0]));
        let m = &out[0].mesh;
        assert!(m.smooth);
        assert_eq!(m.faces.len(), 1);
        assert_eq!(m.faces[0].len(), 4);
        assert_eq!(m.verts.len(), 4);
        let n = m.face_normal(&m.faces[0]);
        assert!((n - Vec3::Z).length() < 1e-5, "{n}");
        assert_eq!(out[1].name, "Moved");
        let t = out[1].matrix.w_axis.truncate();
        assert!((t - Vec3::new(1.0, 2.0, 3.0)).length() < 1e-6, "{t}");
        // UVs parsed (kept for #3).
        let mut f = BlendFile::parse(&b, None).unwrap();
        let me_bi = f.blocks.iter().position(|x| x.code_eq(b"ME")).unwrap();
        let ob_bi = f.blocks.iter().position(|x| x.code_eq(b"OB")).unwrap();
        let ob = f.struct_at(ob_bi, 0);
        let meshes = f.mesh_data(me_bi, &Mat4::IDENTITY, &ob, Some(ob_bi));
        assert_eq!(meshes.len(), 1);
        assert_eq!(meshes[0].uvs, Some(vec![0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0]));
    }

    #[test]
    fn blend_scene_filter() {
        let b = test_file(true);
        let out = read(&b, None, "quad").unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].name, "Cube");
    }

    #[test]
    fn blend_rejects() {
        assert!(read(b"junk", None, "x").is_err());
        assert!(read(b"BLENDER", None, "x").is_err());
        let mut bad = test_file(false);
        bad[7] = b'X';
        assert!(read(&bad, None, "x").is_err());
        let mut bad = test_file(false);
        bad[8] = b'V';
        assert!(read(&bad, None, "x").is_err());
        assert!(read(b"\x28\xB5\x2F\xFDrest", None, "x").is_err()); // zstd
        // No DNA1.
        let b = b"BLENDER-v310".to_vec();
        assert!(read(&b, None, "x").is_err());
    }

    /// The quad file with the extended DNA: an optional mirror modifier
    /// on the first object and/or a Principled node on the material.
    fn test_file_extra(mirror: bool, principled: bool) -> Vec<u8> {
        let mut g = FileGen { sdna: SdnaGen { names: Vec::new(), types: Vec::new(), structs: Vec::new() }, blocks: Vec::new() };
        let d = test_dna(&mut g, true);
        let mut ob = vec![0u8; 178];
        put_str(&mut ob, 0, "OBCube");
        put_u64(&mut ob, 66, 0x2000);
        put_i32(&mut ob, 74, 1);
        put_i32(&mut ob, 86, 5);
        for i in 0..4 {
            put_f32(&mut ob, 90 + i * 20, 1.0);
        }
        if mirror {
            put_u64(&mut ob, 162, 0xD000);
        }
        g.block("OB", d.ob, 0x1000, ob);
        let mut me = vec![0u8; 126];
        put_str(&mut me, 0, "MEQuad");
        put_i32(&mut me, 66, 4);
        put_i32(&mut me, 70, 1);
        put_i32(&mut me, 74, 4);
        put_u64(&mut me, 78, 0x3000);
        put_u64(&mut me, 86, 0x4000);
        put_u64(&mut me, 94, 0x5000);
        put_i32(&mut me, 102, 1);
        put_u64(&mut me, 106, 0x6000);
        g.block("ME", d.me, 0x2000, me);
        let mut mv = vec![0u8; 48];
        for (i, p) in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]].iter().enumerate() {
            for (k, &c) in p.iter().enumerate() {
                put_f32(&mut mv, i * 12 + k * 4, c);
            }
        }
        g.block("DATA", d.mv, 0x3000, mv);
        let mut mp = vec![0u8; 16];
        put_i32(&mut mp, 4, 4);
        put_i32(&mut mp, 12, 1);
        g.block("DATA", d.mp, 0x4000, mp);
        let mut ml = vec![0u8; 16];
        for i in 0..4 {
            put_i32(&mut ml, i * 4, i as i32);
        }
        g.block("DATA", d.ml, 0x5000, ml);
        let mut marr = vec![0u8; 8];
        put_u64(&mut marr, 0, 0x8000);
        g.block("DATA", d._int, 0x6000, marr);
        let mut ma = vec![0u8; 98];
        put_str(&mut ma, 0, "MAMat");
        put_f32(&mut ma, 66, 1.0);
        put_f32(&mut ma, 78, 1.0);
        if principled {
            put_u64(&mut ma, 90, 0xE000);
        }
        g.block("MA", d.ma, 0x8000, ma);
        if mirror {
            let mut mo = vec![0u8; 28];
            put_i32(&mut mo, 0, 3);
            put_i32(&mut mo, 12, 8); // X axis
            put_f32(&mut mo, 16, 0.001);
            g.block("DATA", d.mm, 0xD000, mo);
        }
        if principled {
            let mut nt = vec![0u8; 16];
            put_u64(&mut nt, 0, 0xE100);
            g.block("DATA", d.nt, 0xE000, nt);
            let mut nd = vec![0u8; 88];
            put_str(&mut nd, 0, "ShaderNodeBsdfPrincipled");
            put_u64(&mut nd, 64, 0xE200);
            g.block("DATA", d.nd, 0xE100, nd);
            let mut sk = vec![0u8; 144];
            put_str(&mut sk, 0, "Base Color");
            put_u64(&mut sk, 128, 0xE300);
            g.block("DATA", d.sk, 0xE200, sk);
            let mut sv = vec![0u8; 16];
            put_f32(&mut sv, 0, 0.0);
            put_f32(&mut sv, 4, 1.0);
            put_f32(&mut sv, 8, 0.0);
            put_f32(&mut sv, 12, 1.0);
            g.block("DATA", d.sv, 0xE300, sv);
        }
        let dna = g.sdna.bytes();
        g.block("DNA1", 0, 0, dna);
        g.bytes()
    }

    #[test]
    fn blend_mirror_modifier() {
        let out = read(&test_file_extra(true, false), None, "quad").unwrap();
        assert_eq!(out.len(), 1);
        let m = &out[0].mesh;
        assert_eq!(m.faces.len(), 2);
        // Two corners sat on the mirror plane and merged.
        assert_eq!(m.verts.len(), 6);
        for f in &m.faces {
            let n = m.face_normal(f);
            assert!((n - Vec3::Z).length() < 1e-5, "{n}");
        }
        let (lo, hi) = m.bounds().unwrap();
        assert!((lo - Vec3::new(-1.0, 0.0, 0.0)).length() < 1e-6, "{lo}");
        assert!((hi - Vec3::new(1.0, 1.0, 0.0)).length() < 1e-6, "{hi}");
    }

    #[test]
    fn blend_principled_color_wins() {
        let out = read(&test_file_extra(false, true), None, "quad").unwrap();
        assert_eq!(out.len(), 1);
        // The node's Base Color (linear green), not the red viewport colour.
        assert_eq!(out[0].color, Some([0.0, 1.0, 0.0, 1.0]));
    }

    fn quad_poly() -> Poly {
        Poly {
            pos: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 0.0],
            uv: None,
            starts: vec![0],
            counts: vec![4],
            corner: vec![0, 1, 2, 3],
            mat: vec![0],
            smooth: vec![true],
        }
    }

    #[test]
    fn array_modifier_copies() {
        let mut p = quad_poly();
        BlendFile::array_copies(&mut p, 3, Some([2.0, 0.0, 0.0]), None);
        assert_eq!(p.starts.len(), 3);
        assert_eq!(p.corner.len(), 12);
        assert!((p.pos[2 * 4 * 3] - 4.0).abs() < 1e-6);
    }

    #[test]
    fn subsurf_splits_quad() {
        let mut p = quad_poly();
        BlendFile::subdivide(&mut p, true);
        assert_eq!(p.starts.len(), 4);
        assert!(p.counts.iter().all(|&c| c == 4));
        assert_eq!(p.pos.len() / 3, 9);
    }

    #[test]
    fn blend_gzip() {
        let raw = test_file(false);
        let deflated = miniz_oxide::deflate::compress_to_vec(&raw, 6);
        let mut b = vec![0x1F, 0x8B, 0x08, 0x00, 0, 0, 0, 0, 0, 0xFF];
        b.extend(&deflated);
        b.extend(0u32.to_le_bytes()); // crc (unchecked)
        b.extend((raw.len() as u32).to_le_bytes());
        let out = read(&b, None, "quad").unwrap();
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].name, "Cube");
    }

    #[test]
    fn blend_multi_material_slots_preserved_in_read_nodes() {
        let mut g = FileGen { sdna: SdnaGen { names: Vec::new(), types: Vec::new(), structs: Vec::new() }, blocks: Vec::new() };
        let d = test_dna(&mut g, false);
        let mut ob = vec![0u8; 162];
        put_str(&mut ob, 0, "OBTwoMat");
        put_u64(&mut ob, 66, 0x2000);
        put_i32(&mut ob, 74, 1);
        put_i32(&mut ob, 86, 5);
        for i in 0..4 {
            put_f32(&mut ob, 90 + i * 20, 1.0);
        }
        g.block("OB", d.ob, 0x1000, ob);
        // 6 vertices, 2 quads (mat_nr 0 and 1), 8 loops, totcol = 2.
        let mut me = vec![0u8; 126];
        put_str(&mut me, 0, "METwo");
        put_i32(&mut me, 66, 6);
        put_i32(&mut me, 70, 2);
        put_i32(&mut me, 74, 8);
        put_u64(&mut me, 78, 0x3000);
        put_u64(&mut me, 86, 0x4000);
        put_u64(&mut me, 94, 0x5000);
        put_i32(&mut me, 102, 2);
        put_u64(&mut me, 106, 0x6000);
        g.block("ME", d.me, 0x2000, me);
        let verts = [
            [0.0f32, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 1.0, 0.0],
            [0.0, 1.0, 0.0],
            [2.0, 0.0, 0.0],
            [2.0, 1.0, 0.0],
        ];
        let mut mv = vec![0u8; verts.len() * 12];
        for (i, p) in verts.iter().enumerate() {
            for (k, &c) in p.iter().enumerate() {
                put_f32(&mut mv, i * 12 + k * 4, c);
            }
        }
        g.block("DATA", d.mv, 0x3000, mv);
        // Two MPoly structs (16 bytes each): face 0 -> mat_nr = 0, face 1 -> mat_nr = 1.
        let mut mp = vec![0u8; 32];
        put_i32(&mut mp, 0, 0);
        put_i32(&mut mp, 4, 4);
        put_i32(&mut mp, 8, 0);
        put_i32(&mut mp, 12, 1);
        put_i32(&mut mp, 16, 4);
        put_i32(&mut mp, 20, 4);
        put_i32(&mut mp, 24, 1);
        put_i32(&mut mp, 28, 1);
        g.block("DATA", d.mp, 0x4000, mp);
        let loops = [0i32, 1, 2, 3, 1, 4, 5, 2];
        let mut ml = vec![0u8; loops.len() * 4];
        for (i, &v) in loops.iter().enumerate() {
            put_i32(&mut ml, i * 4, v);
        }
        g.block("DATA", d.ml, 0x5000, ml);
        // Pointer array to 2 materials.
        let mut marr = vec![0u8; 16];
        put_u64(&mut marr, 0, 0x8000);
        put_u64(&mut marr, 8, 0x8100);
        g.block("DATA", d._int, 0x6000, marr);
        let mut ma0 = vec![0u8; 98];
        put_str(&mut ma0, 0, "MARed");
        put_f32(&mut ma0, 66, 1.0);
        put_f32(&mut ma0, 78, 1.0);
        put_f32(&mut ma0, 82, 0.25);
        put_f32(&mut ma0, 86, 0.1);
        g.block("MA", d.ma, 0x8000, ma0);
        let mut ma1 = vec![0u8; 98];
        put_str(&mut ma1, 0, "MABlue");
        put_f32(&mut ma1, 74, 1.0);
        put_f32(&mut ma1, 78, 1.0);
        put_f32(&mut ma1, 82, 0.75);
        put_f32(&mut ma1, 86, 0.9);
        g.block("MA", d.ma, 0x8100, ma1);
        let dna = g.sdna.bytes();
        g.block("DNA1", 0, 0, dna);
        let bytes = g.bytes();

        // Legacy `read` splits into 2 parts.
        let split = read(&bytes, None, "two").unwrap();
        assert_eq!(split.len(), 2);

        // `read_nodes` keeps 1 welded mesh with 2 material slots and `face_materials = [0, 1]`.
        let nodes = read_nodes(&bytes, None, "two").unwrap();
        assert_eq!(nodes.len(), 1);
        let mut scene = crate::scene::Scene::default();
        let ids = crate::io::add_to_scene(&mut scene, nodes, Vec3::ZERO);
        let obj = scene.get(ids[0]).unwrap();
        assert_eq!(obj.name, "TwoMat");
        assert_eq!(obj.material_slot_count(), 2);
        assert_eq!(obj.material_at(0).base_color, [1.0, 0.0, 0.0, 1.0]);
        assert!((obj.material_at(0).roughness - 0.25).abs() < 1e-5);
        assert_eq!(obj.material_at(1).base_color, [0.0, 0.0, 1.0, 1.0]);
        assert!((obj.material_at(1).metallic - 0.9).abs() < 1e-5);
        let m = obj.mesh().unwrap();
        assert_eq!(m.verts.len(), 6);
        assert_eq!(m.faces.len(), 2);
        assert_eq!(m.face_materials, vec![0, 1]);
    }
}
