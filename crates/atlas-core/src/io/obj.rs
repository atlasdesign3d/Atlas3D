//! Wavefront OBJ (read groups/objects, write with object names).

use super::{y_up_to_z_up, z_up_to_y_up, Imported};
use crate::mesh::Mesh;
use glam::{Mat4, Vec3};
use std::fmt::Write;

pub fn read(text: &str, default_name: &str) -> Result<Vec<Imported>, String> {
    let mut positions: Vec<Vec3> = Vec::new();
    let mut out: Vec<Imported> = Vec::new();
    // Per-object vertex remap (global index -> local index).
    let mut cur_name = default_name.to_string();
    let mut cur = Mesh::default();
    let mut remap: std::collections::HashMap<usize, u32> = Default::default();
    let flush = |name: &str, m: &mut Mesh, remap: &mut std::collections::HashMap<usize, u32>, out: &mut Vec<Imported>| {
        if !m.faces.is_empty() {
            out.push(Imported { name: name.to_string(), mesh: std::mem::take(m), matrix: Mat4::IDENTITY, color: None });
        }
        *m = Mesh::default();
        remap.clear();
    };
    for (ln, line) in text.lines().enumerate() {
        let mut it = line.split_whitespace();
        match it.next() {
            Some("v") => {
                let c: Vec<f32> = it.take(3).filter_map(|s| s.parse().ok()).collect();
                if c.len() < 3 {
                    return Err(format!("line {}: bad vertex", ln + 1));
                }
                positions.push(y_up_to_z_up(Vec3::new(c[0], c[1], c[2])));
            }
            Some("o") | Some("g") => {
                let n = it.collect::<Vec<_>>().join(" ");
                flush(&cur_name, &mut cur, &mut remap, &mut out);
                if !n.is_empty() {
                    cur_name = n;
                }
            }
            Some("f") => {
                let mut face = Vec::new();
                for tok in it {
                    let idx: i64 = tok.split('/').next().and_then(|s| s.parse().ok()).ok_or(format!("line {}: bad face", ln + 1))?;
                    let gi = if idx < 0 { positions.len() as i64 + idx } else { idx - 1 };
                    if gi < 0 || gi as usize >= positions.len() {
                        return Err(format!("line {}: face index out of range", ln + 1));
                    }
                    let gi = gi as usize;
                    let li = *remap.entry(gi).or_insert_with(|| {
                        cur.verts.push(positions[gi]);
                        cur.verts.len() as u32 - 1
                    });
                    face.push(li);
                }
                if face.len() >= 3 {
                    cur.faces.push(face);
                }
            }
            Some("s") => cur.smooth = it.next().is_some_and(|s| s != "off" && s != "0"),
            _ => {}
        }
    }
    flush(&cur_name, &mut cur, &mut remap, &mut out);
    Ok(out)
}

/// Write meshes already in world space (Z-up) to OBJ text (Y-up).
pub fn write(objects: &[(String, Mesh)]) -> String {
    let mut s = String::from("# ATLAS 3D\n");
    let mut base = 1;
    for (name, m) in objects {
        let _ = writeln!(s, "o {}", name.replace(char::is_whitespace, "_"));
        for v in &m.verts {
            let p = z_up_to_y_up(*v);
            let _ = writeln!(s, "v {:.6} {:.6} {:.6}", p.x, p.y, p.z);
        }
        let _ = writeln!(s, "s {}", if m.smooth { 1 } else { 0 });
        for f in &m.faces {
            s.push('f');
            for i in f {
                let _ = write!(s, " {}", *i as usize + base);
            }
            s.push('\n');
        }
        base += m.verts.len();
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let cube = crate::primitives::cube(2.0);
        let txt = write(&[("Cube".into(), cube.clone())]);
        let back = read(&txt, "x").unwrap();
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].name, "Cube");
        let m = &back[0].mesh;
        assert_eq!(m.faces.len(), cube.faces.len());
        for (fa, fb) in m.faces.iter().zip(&cube.faces) {
            for (a, b) in fa.iter().zip(fb) {
                assert!(m.verts[*a as usize].distance(cube.verts[*b as usize]) < 1e-5);
            }
        }
    }
}
