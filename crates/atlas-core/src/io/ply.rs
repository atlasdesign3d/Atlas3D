//! PLY reader (ASCII and binary little-endian; vertex x/y/z + face lists).

use super::y_up_to_z_up;
use crate::mesh::Mesh;
use glam::Vec3;

struct Prop {
    ty: String,
    list: Option<(String, String)>,
    name: String,
}

fn size_of(t: &str) -> usize {
    match t {
        "char" | "uchar" | "int8" | "uint8" => 1,
        "short" | "ushort" | "int16" | "uint16" => 2,
        "double" | "float64" => 8,
        _ => 4,
    }
}

fn read_bin(b: &[u8], o: &mut usize, t: &str) -> Result<f64, String> {
    let n = size_of(t);
    let s = b.get(*o..*o + n).ok_or("PLY truncated")?;
    *o += n;
    Ok(match t {
        "char" | "int8" => s[0] as i8 as f64,
        "uchar" | "uint8" => s[0] as f64,
        "short" | "int16" => i16::from_le_bytes([s[0], s[1]]) as f64,
        "ushort" | "uint16" => u16::from_le_bytes([s[0], s[1]]) as f64,
        "int" | "int32" => i32::from_le_bytes(s.try_into().unwrap()) as f64,
        "uint" | "uint32" => u32::from_le_bytes(s.try_into().unwrap()) as f64,
        "double" | "float64" => f64::from_le_bytes(s.try_into().unwrap()),
        _ => f32::from_le_bytes(s.try_into().unwrap()) as f64,
    })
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
    let mut elements: Vec<(String, usize, Vec<Prop>)> = Vec::new();
    for line in header.lines() {
        let w: Vec<&str> = line.split_whitespace().collect();
        match w.as_slice() {
            ["format", f, ..] => format = f.to_string(),
            ["element", n, c] => elements.push((n.to_string(), c.parse().map_err(|_| "bad PLY count")?, vec![])),
            ["property", "list", ct, it, name] => {
                if let Some(e) = elements.last_mut() {
                    e.2.push(Prop { ty: String::new(), list: Some((ct.to_string(), it.to_string())), name: name.to_string() })
                }
            }
            ["property", t, name] => {
                if let Some(e) = elements.last_mut() {
                    e.2.push(Prop { ty: t.to_string(), list: None, name: name.to_string() })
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
    let text = if ascii { String::from_utf8_lossy(&bytes[body..]).into_owned() } else { String::new() };
    let mut tokens = text.split_whitespace();
    let mut o = body;
    let mut next = |t: &str, o: &mut usize| -> Result<f64, String> {
        if ascii {
            tokens.next().and_then(|s| s.parse().ok()).ok_or_else(|| "PLY truncated".to_string())
        } else {
            read_bin(bytes, o, t)
        }
    };
    for (name, count, props) in &elements {
        for _ in 0..*count {
            let mut p = [0f32; 3];
            for pr in props {
                if let Some((ct, it)) = &pr.list {
                    let n = next(ct, &mut o)? as usize;
                    let mut f = Vec::with_capacity(n);
                    for _ in 0..n {
                        f.push(next(it, &mut o)? as u32);
                    }
                    if name == "face" && (pr.name == "vertex_indices" || pr.name == "vertex_index") && n >= 3 {
                        m.faces.push(f);
                    }
                } else {
                    let v = next(&pr.ty, &mut o)? as f32;
                    match pr.name.as_str() {
                        "x" => p[0] = v,
                        "y" => p[1] = v,
                        "z" => p[2] = v,
                        _ => {}
                    }
                }
            }
            if name == "vertex" {
                m.verts.push(y_up_to_z_up(Vec3::from_array(p)));
            }
        }
    }
    let nv = m.verts.len() as u32;
    if m.faces.iter().flatten().any(|&i| i >= nv) {
        return Err("PLY face index out of range".into());
    }
    Ok(m)
}

#[cfg(test)]
mod tests {
    #[test]
    fn ascii_triangle() {
        let src = b"ply\nformat ascii 1.0\nelement vertex 3\nproperty float x\nproperty float y\nproperty float z\nelement face 1\nproperty list uchar int vertex_indices\nend_header\n0 0 0\n1 0 0\n0 1 0\n3 0 1 2\n";
        let m = super::read(src).unwrap();
        assert_eq!(m.verts.len(), 3);
        assert_eq!(m.faces.len(), 1);
    }
}
