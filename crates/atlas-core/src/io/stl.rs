//! STL (binary and ASCII). Common for 3D printing.


use crate::mesh::Mesh;
use glam::Vec3;

pub fn read(bytes: &[u8]) -> Result<Mesh, String> {
    let looks_ascii = bytes.starts_with(b"solid") && {
        let n = if bytes.len() >= 84 { u32::from_le_bytes(bytes[80..84].try_into().unwrap()) as usize } else { 0 };
        84 + n * 50 != bytes.len()
    };
    let mut m = Mesh::default();
    if looks_ascii {
        let text = String::from_utf8_lossy(bytes);
        let mut face = Vec::new();
        for line in text.lines() {
            let mut it = line.split_whitespace();
            if it.next() == Some("vertex") {
                let c: Vec<f32> = it.filter_map(|s| s.parse().ok()).collect();
                if c.len() == 3 {
                    m.verts.push(Vec3::new(c[0], c[1], c[2]));
                    face.push(m.verts.len() as u32 - 1);
                }
                if face.len() == 3 {
                    m.faces.push(std::mem::take(&mut face));
                }
            }
        }
    } else {
        if bytes.len() < 84 {
            return Err("STL file too short".into());
        }
        let n = u32::from_le_bytes(bytes[80..84].try_into().unwrap()) as usize;
        if bytes.len() < 84 + n * 50 {
            return Err("STL file truncated".into());
        }
        let f = |o: usize| f32::from_le_bytes(bytes[o..o + 4].try_into().unwrap());
        for t in 0..n {
            let o = 84 + t * 50 + 12;
            for k in 0..3 {
                let p = o + k * 12;
                m.verts.push(Vec3::new(f(p), f(p + 4), f(p + 8)));
            }
            let b = m.verts.len() as u32 - 3;
            m.faces.push(vec![b, b + 1, b + 2]);
        }
    }
    m.merge_by_distance(1e-6);
    Ok(m)
}

/// Binary STL, Z-up kept (what slicers expect).
pub fn write(meshes: &[Mesh]) -> Vec<u8> {
    let tris: Vec<[Vec3; 3]> = meshes
        .iter()
        .flat_map(|m| m.triangles().map(move |[a, b, c]| [m.verts[a as usize], m.verts[b as usize], m.verts[c as usize]]))
        .collect();
    let mut out = vec![0u8; 80];
    out[..18].copy_from_slice(b"ATLAS 3D export   ");
    out.extend_from_slice(&(tris.len() as u32).to_le_bytes());
    for t in tris {
        let n = (t[1] - t[0]).cross(t[2] - t[0]).normalize_or_zero();
        for v in [n, t[0], t[1], t[2]] {
            for c in v.to_array() {
                out.extend_from_slice(&c.to_le_bytes());
            }
        }
        out.extend_from_slice(&[0, 0]);
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn roundtrip() {
        let c = crate::primitives::cube(2.0);
        let b = super::write(std::slice::from_ref(&c));
        let back = super::read(&b).unwrap();
        assert_eq!(back.verts.len(), 8);
        assert_eq!(back.faces.len(), 12);
    }
}
