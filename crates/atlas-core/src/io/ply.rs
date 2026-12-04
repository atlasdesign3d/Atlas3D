//! PLY reader (ASCII and binary little-endian; vertex x/y/z + face lists).

use super::{parse_i64_ascii, y_up_to_z_up, z_up_to_y_up};
use crate::mesh::Mesh;
use glam::Vec3;

#[derive(Clone, Copy, PartialEq, Eq)]
enum PlyTy {
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    F32,
    F64,
}

impl PlyTy {
    fn parse_name(t: &str) -> Self {
        match t {
            "char" | "int8" => Self::I8,
            "uchar" | "uint8" => Self::U8,
            "short" | "int16" => Self::I16,
            "ushort" | "uint16" => Self::U16,
            "int" | "int32" => Self::I32,
            "uint" | "uint32" => Self::U32,
            "double" | "float64" => Self::F64,
            _ => Self::F32,
        }
    }

    #[inline]
    const fn size(self) -> usize {
        match self {
            Self::I8 | Self::U8 => 1,
            Self::I16 | Self::U16 => 2,
            Self::F64 => 8,
            Self::I32 | Self::U32 | Self::F32 => 4,
        }
    }

    #[inline]
    const fn is_float(self) -> bool {
        matches!(self, Self::F32 | Self::F64)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PropRole {
    X,
    Y,
    Z,
    Color { chan: usize, is_float: bool },
    VertexIndices,
    Other,
}

#[derive(Clone, Copy)]
enum Prop {
    Scalar { ty: PlyTy, role: PropRole },
    List { count_ty: PlyTy, item_ty: PlyTy, is_face_idx: bool },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ElemKind {
    Vertex,
    Face,
    Other,
}

#[inline]
fn read_bin(b: &[u8], o: &mut usize, ty: PlyTy) -> Result<f64, String> {
    let n = ty.size();
    let s = b.get(*o..*o + n).ok_or("PLY truncated")?;
    *o += n;
    Ok(match ty {
        PlyTy::I8 => s[0] as i8 as f64,
        PlyTy::U8 => s[0] as f64,
        PlyTy::I16 => i16::from_le_bytes([s[0], s[1]]) as f64,
        PlyTy::U16 => u16::from_le_bytes([s[0], s[1]]) as f64,
        PlyTy::I32 => i32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f64,
        PlyTy::U32 => u32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f64,
        PlyTy::F64 => f64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]),
        PlyTy::F32 => f32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f64,
    })
}

#[inline]
fn read_bin_u32(b: &[u8], o: &mut usize, ty: PlyTy) -> Result<u32, String> {
    let n = ty.size();
    let s = b.get(*o..*o + n).ok_or("PLY truncated")?;
    *o += n;
    Ok(match ty {
        PlyTy::I8 => s[0] as i8 as u32,
        PlyTy::U8 => s[0] as u32,
        PlyTy::I16 => i16::from_le_bytes([s[0], s[1]]) as u32,
        PlyTy::U16 => u16::from_le_bytes([s[0], s[1]]) as u32,
        PlyTy::I32 => i32::from_le_bytes([s[0], s[1], s[2], s[3]]) as u32,
        PlyTy::U32 => u32::from_le_bytes([s[0], s[1], s[2], s[3]]),
        PlyTy::F64 => f64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]) as u32,
        PlyTy::F32 => f32::from_le_bytes([s[0], s[1], s[2], s[3]]) as u32,
    })
}

#[inline]
fn read_ascii_f32<'a>(tokens: &mut impl Iterator<Item = &'a str>, ty: PlyTy) -> Result<f32, String> {
    let tok = tokens.next().ok_or_else(|| "PLY truncated".to_string())?;
    if !ty.is_float() {
        if let Some(i) = parse_i64_ascii(tok) {
            return Ok(i as f32);
        }
    }
    tok.parse::<f64>().map(|v| v as f32).map_err(|_| "PLY truncated".to_string())
}

#[inline]
fn read_ascii_u32<'a>(tokens: &mut impl Iterator<Item = &'a str>) -> Result<u32, String> {
    let tok = tokens.next().ok_or_else(|| "PLY truncated".to_string())?;
    if let Some(i) = parse_i64_ascii(tok) {
        return Ok(i as u32);
    }
    tok.parse::<f64>().map(|v| v as u32).map_err(|_| "PLY truncated".to_string())
}

pub fn read(bytes: &[u8]) -> Result<Mesh, String> {
    let end = bytes.windows(10).position(|w| w == b"end_header").ok_or("not a PLY file")?;
    let header = String::from_utf8_lossy(&bytes[..end]);
    let mut body = end + 10;
    while body < bytes.len() && (bytes[body] == b'\r' || bytes[body] == b'\n') {
        body += 1;
        if bytes[body - 1] == b'\n' {
            break;
        }
    }
    let mut format = "ascii".to_string();
    let mut elements: Vec<(ElemKind, usize, Vec<Prop>)> = Vec::new();
    for line in header.lines() {
        let mut it = line.split_ascii_whitespace();
        match it.next() {
            Some("format") => {
                if let Some(f) = it.next() {
                    format = f.to_string();
                }
            }
            Some("element") => {
                if let (Some(n), Some(c)) = (it.next(), it.next()) {
                    let kind = match n {
                        "vertex" => ElemKind::Vertex,
                        "face" => ElemKind::Face,
                        _ => ElemKind::Other,
                    };
                    elements.push((kind, c.parse().map_err(|_| "bad PLY count")?, Vec::new()));
                }
            }
            Some("property") => {
                if let Some(e) = elements.last_mut() {
                    match it.next() {
                        Some("list") => {
                            if let (Some(ct), Some(it_ty), Some(name)) = (it.next(), it.next(), it.next()) {
                                let is_face_idx = e.0 == ElemKind::Face
                                    && (name == "vertex_indices" || name == "vertex_index");
                                e.2.push(Prop::List {
                                    count_ty: PlyTy::parse_name(ct),
                                    item_ty: PlyTy::parse_name(it_ty),
                                    is_face_idx,
                                });
                            }
                        }
                        Some(t) => {
                            if let Some(name) = it.next() {
                                let ty = PlyTy::parse_name(t);
                                let role = match name {
                                    "x" => PropRole::X,
                                    "y" => PropRole::Y,
                                    "z" => PropRole::Z,
                                    "red" => PropRole::Color { chan: 0, is_float: ty.is_float() },
                                    "green" => PropRole::Color { chan: 1, is_float: ty.is_float() },
                                    "blue" => PropRole::Color { chan: 2, is_float: ty.is_float() },
                                    "alpha" => PropRole::Color { chan: 3, is_float: ty.is_float() },
                                    "vertex_indices" | "vertex_index" => PropRole::VertexIndices,
                                    _ => PropRole::Other,
                                };
                                e.2.push(Prop::Scalar { ty, role });
                            }
                        }
                        None => {}
                    }
                }
            }
            _ => {}
        }
    }
    if format == "binary_big_endian" {
        return Err("big-endian PLY is not supported".into());
    }
    let mut m = Mesh::default();
    let ascii = format == "ascii";
    let mut colors: Vec<[f32; 4]> = Vec::new();

    if ascii {
        let text = String::from_utf8_lossy(&bytes[body..]);
        let mut tokens = text.split_ascii_whitespace();
        for &(kind, count, ref props) in &elements {
            let safe_cap = count.min(bytes.len().saturating_sub(body) / 2 + 1);
            match kind {
                ElemKind::Vertex => {
                    m.verts.reserve(safe_cap);
                    let has_color_prop = props.iter().any(|p| matches!(p, Prop::Scalar { role: PropRole::Color { .. }, .. }));
                    if has_color_prop {
                        colors.reserve(safe_cap);
                    }
                }
                ElemKind::Face => m.faces.reserve(safe_cap),
                ElemKind::Other => {}
            }
            for _ in 0..count {
                let mut p = [0f32; 3];
                let mut col = [1.0f32; 4];
                let mut has_col = false;
                for &pr in props {
                    match pr {
                        Prop::List { is_face_idx, .. } => {
                            let n = read_ascii_u32(&mut tokens)? as usize;
                            if is_face_idx && n >= 3 {
                                let mut f = Vec::with_capacity(n);
                                for _ in 0..n {
                                    f.push(read_ascii_u32(&mut tokens)?);
                                }
                                m.faces.push(f);
                            } else {
                                for _ in 0..n {
                                    let _ = read_ascii_u32(&mut tokens)?;
                                }
                            }
                        }
                        Prop::Scalar { ty, role } => {
                            let v = read_ascii_f32(&mut tokens, ty)?;
                            match role {
                                PropRole::X => p[0] = v,
                                PropRole::Y => p[1] = v,
                                PropRole::Z => p[2] = v,
                                PropRole::Color { chan, is_float } => {
                                    let v = if is_float { v } else { v * (1.0 / 255.0) };
                                    col[chan] = v.clamp(0.0, 1.0);
                                    has_col = true;
                                }
                                PropRole::VertexIndices | PropRole::Other => {}
                            }
                        }
                    }
                }
                if kind == ElemKind::Vertex {
                    m.verts.push(y_up_to_z_up(Vec3::from_array(p)));
                    if has_col {
                        colors.resize(m.verts.len() - 1, [1.0; 4]);
                        colors.push(col);
                    }
                }
            }
        }
    } else {
        let mut o = body;
        for &(kind, count, ref props) in &elements {
            let safe_cap = count.min(bytes.len().saturating_sub(o));
            match kind {
                ElemKind::Vertex => {
                    m.verts.reserve(safe_cap);
                    let has_color_prop = props.iter().any(|p| matches!(p, Prop::Scalar { role: PropRole::Color { .. }, .. }));
                    if has_color_prop {
                        colors.reserve(safe_cap);
                    }
                    // Fast paths for standard binary vertex layouts (f32 xyz, optional u8 rgb/rgba).
                    let is_xyz_f32 = props.len() == 3
                        && matches!(props[0], Prop::Scalar { ty: PlyTy::F32, role: PropRole::X })
                        && matches!(props[1], Prop::Scalar { ty: PlyTy::F32, role: PropRole::Y })
                        && matches!(props[2], Prop::Scalar { ty: PlyTy::F32, role: PropRole::Z });
                    let is_xyz_rgba_u8 = props.len() == 7
                        && matches!(props[0], Prop::Scalar { ty: PlyTy::F32, role: PropRole::X })
                        && matches!(props[1], Prop::Scalar { ty: PlyTy::F32, role: PropRole::Y })
                        && matches!(props[2], Prop::Scalar { ty: PlyTy::F32, role: PropRole::Z })
                        && matches!(props[3], Prop::Scalar { ty: PlyTy::U8, role: PropRole::Color { chan: 0, .. } })
                        && matches!(props[4], Prop::Scalar { ty: PlyTy::U8, role: PropRole::Color { chan: 1, .. } })
                        && matches!(props[5], Prop::Scalar { ty: PlyTy::U8, role: PropRole::Color { chan: 2, .. } })
                        && matches!(props[6], Prop::Scalar { ty: PlyTy::U8, role: PropRole::Color { chan: 3, .. } });
                    if is_xyz_f32 {
                        let need = count.checked_mul(12).ok_or("PLY truncated")?;
                        let slice = bytes.get(o..o.checked_add(need).ok_or("PLY truncated")?).ok_or("PLY truncated")?;
                        o += need;
                        for rec in slice.as_chunks::<12>().0 {
                            let x = f32::from_le_bytes([rec[0], rec[1], rec[2], rec[3]]);
                            let y = f32::from_le_bytes([rec[4], rec[5], rec[6], rec[7]]);
                            let z = f32::from_le_bytes([rec[8], rec[9], rec[10], rec[11]]);
                            m.verts.push(y_up_to_z_up(Vec3::new(x, y, z)));
                        }
                        continue;
                    }
                    if is_xyz_rgba_u8 {
                        let need = count.checked_mul(16).ok_or("PLY truncated")?;
                        let slice = bytes.get(o..o.checked_add(need).ok_or("PLY truncated")?).ok_or("PLY truncated")?;
                        o += need;
                        colors.resize(m.verts.len(), [1.0; 4]);
                        for rec in slice.as_chunks::<16>().0 {
                            let x = f32::from_le_bytes([rec[0], rec[1], rec[2], rec[3]]);
                            let y = f32::from_le_bytes([rec[4], rec[5], rec[6], rec[7]]);
                            let z = f32::from_le_bytes([rec[8], rec[9], rec[10], rec[11]]);
                            m.verts.push(y_up_to_z_up(Vec3::new(x, y, z)));
                            colors.push([
                                rec[12] as f32 * (1.0 / 255.0),
                                rec[13] as f32 * (1.0 / 255.0),
                                rec[14] as f32 * (1.0 / 255.0),
                                rec[15] as f32 * (1.0 / 255.0),
                            ]);
                        }
                        continue;
                    }
                }
                ElemKind::Face => {
                    m.faces.reserve(safe_cap);
                    // Fast path for standard binary face list (`list uchar uint/int vertex_indices`).
                    if props.len() == 1 {
                        if let Prop::List { count_ty: PlyTy::U8, item_ty: PlyTy::U32 | PlyTy::I32, is_face_idx: true } = props[0] {
                            for _ in 0..count {
                                let n = *bytes.get(o).ok_or("PLY truncated")? as usize;
                                o += 1;
                                let need = n.checked_mul(4).ok_or("PLY truncated")?;
                                let slice = bytes.get(o..o.checked_add(need).ok_or("PLY truncated")?).ok_or("PLY truncated")?;
                                o += need;
                                if n >= 3 {
                                    let mut f = Vec::with_capacity(n);
                                    for c in slice.as_chunks::<4>().0 {
                                        f.push(u32::from_le_bytes(*c));
                                    }
                                    m.faces.push(f);
                                }
                            }
                            continue;
                        }
                    }
                }
                ElemKind::Other => {}
            }
            for _ in 0..count {
                let mut p = [0f32; 3];
                let mut col = [1.0f32; 4];
                let mut has_col = false;
                for &pr in props {
                    match pr {
                        Prop::List { count_ty, item_ty, is_face_idx } => {
                            let n = read_bin_u32(bytes, &mut o, count_ty)? as usize;
                            if is_face_idx && n >= 3 {
                                let mut f = Vec::with_capacity(n);
                                for _ in 0..n {
                                    f.push(read_bin_u32(bytes, &mut o, item_ty)?);
                                }
                                m.faces.push(f);
                            } else {
                                let skip = n.checked_mul(item_ty.size()).ok_or("PLY truncated")?;
                                let next = o.checked_add(skip).ok_or("PLY truncated")?;
                                if next > bytes.len() {
                                    return Err("PLY truncated".into());
                                }
                                o = next;
                            }
                        }
                        Prop::Scalar { ty, role } => {
                            let v = read_bin(bytes, &mut o, ty)? as f32;
                            match role {
                                PropRole::X => p[0] = v,
                                PropRole::Y => p[1] = v,
                                PropRole::Z => p[2] = v,
                                PropRole::Color { chan, is_float } => {
                                    let v = if is_float { v } else { v * (1.0 / 255.0) };
                                    col[chan] = v.clamp(0.0, 1.0);
                                    has_col = true;
                                }
                                PropRole::VertexIndices | PropRole::Other => {}
                            }
                        }
                    }
                }
                if kind == ElemKind::Vertex {
                    m.verts.push(y_up_to_z_up(Vec3::from_array(p)));
                    if has_col {
                        colors.resize(m.verts.len() - 1, [1.0; 4]);
                        colors.push(col);
                    }
                }
            }
        }
    }
    let nv = m.verts.len() as u32;
    if m.faces.iter().flatten().any(|&i| i >= nv) {
        return Err("PLY face index out of range".into());
    }
    if !colors.is_empty() {
        colors.resize(m.verts.len(), [1.0; 4]);
        m.vcolors = colors;
    }
    Ok(m)
}

/// Binary little-endian PLY (Y-up like the reader), world-space meshes
/// joined into one. Vertex colors are written as `red green blue alpha`
/// when any mesh has them.
pub fn write(meshes: &[Mesh]) -> Vec<u8> {
    let colored = meshes.iter().any(|m| m.has_vcolors());
    let nv: usize = meshes.iter().map(|m| m.verts.len()).sum();
    let mut nf = 0usize;
    let mut face_bytes = 0usize;
    for m in meshes {
        for f in &m.faces {
            if f.len() >= 3 {
                nf += 1;
                face_bytes += 1 + f.len().min(255) * 4;
            }
        }
    }
    let mut out = format!(
        "ply\nformat binary_little_endian 1.0\ncomment ATLAS 3D export\nelement vertex {nv}\nproperty float x\nproperty float y\nproperty float z\n{}element face {nf}\nproperty list uchar uint vertex_indices\nend_header\n",
        if colored { "property uchar red\nproperty uchar green\nproperty uchar blue\nproperty uchar alpha\n" } else { "" }
    )
    .into_bytes();
    let vert_stride = if colored { 16 } else { 12 };
    out.reserve(nv * vert_stride + face_bytes);
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    for m in meshes {
        if colored {
            for (i, v) in m.verts.iter().enumerate() {
                let p = z_up_to_y_up(*v);
                let c = m.vcolor_at(i);
                let mut rec = [0u8; 16];
                rec[0..4].copy_from_slice(&p.x.to_le_bytes());
                rec[4..8].copy_from_slice(&p.y.to_le_bytes());
                rec[8..12].copy_from_slice(&p.z.to_le_bytes());
                rec[12] = byte(c[0]);
                rec[13] = byte(c[1]);
                rec[14] = byte(c[2]);
                rec[15] = byte(c[3]);
                out.extend_from_slice(&rec);
            }
        } else {
            for v in &m.verts {
                let p = z_up_to_y_up(*v);
                let mut rec = [0u8; 12];
                rec[0..4].copy_from_slice(&p.x.to_le_bytes());
                rec[4..8].copy_from_slice(&p.y.to_le_bytes());
                rec[8..12].copy_from_slice(&p.z.to_le_bytes());
                out.extend_from_slice(&rec);
            }
        }
    }
    let mut base = 0u32;
    for m in meshes {
        for f in m.faces.iter().filter(|f| f.len() >= 3) {
            let n = f.len().min(255);
            out.push(n as u8);
            for &i in &f[..n] {
                out.extend_from_slice(&(base + i).to_le_bytes());
            }
        }
        base += m.verts.len() as u32;
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn ascii_triangle() {
        let src = b"ply\nformat ascii 1.0\nelement vertex 3\nproperty float x\nproperty float y\nproperty float z\nelement face 1\nproperty list uchar int vertex_indices\nend_header\n0 0 0\n1 0 0\n0 1 0\n3 0 1 2\n";
        let m = super::read(src).unwrap();
        assert_eq!(m.verts.len(), 3);
        assert_eq!(m.faces.len(), 1);
        assert!(m.vcolors.is_empty());
    }

    #[test]
    fn vertex_colors_roundtrip() {
        let mut c = crate::primitives::cube(2.0);
        c.fill_all_vertices([1.0, 0.0, 0.5, 1.0]);
        c.vcolors[3] = [0.0, 1.0, 0.0, 1.0];
        let back = super::read(&super::write(std::slice::from_ref(&c))).unwrap();
        assert_eq!(back.verts.len(), 8);
        assert_eq!(back.faces.len(), c.faces.len());
        assert!(back.has_vcolors());
        assert!((back.vcolors[3][1] - 1.0).abs() < 0.01 && back.vcolors[3][0] < 0.01);
        assert!((back.vcolors[0][2] - 0.5).abs() < 0.01);
        // Positions survive the Y-up round trip.
        assert!((back.verts[5] - c.verts[5]).length() < 1e-5);
    }

    #[test]
    fn plain_meshes_write_no_colors() {
        let b = super::write(&[crate::primitives::cube(1.0)]);
        assert!(!String::from_utf8_lossy(&b[..120]).contains("red"));
        assert!(super::read(&b).unwrap().vcolors.is_empty());
    }
}
