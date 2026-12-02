//! STL (binary and ASCII). Common for 3D printing.


use super::{exact_vert_key, FastMap};
use crate::mesh::Mesh;
use glam::Vec3;

#[inline]
fn add_vert(m: &mut Mesh, dedup: &mut FastMap<[u32; 3], u32>, v: Vec3) -> u32 {
    if let Some(key) = exact_vert_key(v) {
        *dedup.entry(key).or_insert_with(|| {
            let idx = m.verts.len() as u32;
            m.verts.push(v);
            idx
        })
    } else {
        let idx = m.verts.len() as u32;
        m.verts.push(v);
        idx
    }
}

pub fn read(bytes: &[u8]) -> Result<Mesh, String> {
    let looks_ascii = bytes.starts_with(b"solid") && {
        let n = if bytes.len() >= 84 { u32::from_le_bytes(bytes[80..84].try_into().unwrap()) as usize } else { 0 };
        84 + n * 50 != bytes.len()
    };
    let mut m = Mesh::default();
    if looks_ascii {
        let text = String::from_utf8_lossy(bytes);
        let est_tris = bytes.len() / 200;
        m.faces.reserve(est_tris);
        m.verts.reserve(est_tris / 2 + 16);
        let mut dedup: FastMap<[u32; 3], u32> = FastMap::with_capacity_and_hasher(est_tris / 2 + 16, Default::default());
        let mut tri = [0u32; 3];
        let mut count = 0usize;
        for line in text.lines() {
            let trimmed = line.trim_start();
            if !trimmed.starts_with("vertex") {
                continue;
            }
            let mut it = trimmed.split_ascii_whitespace();
            if it.next() == Some("vertex") {
                let mut c = [0.0f32; 3];
                let mut k = 0usize;
                for tok in it {
                    if let Ok(v) = tok.parse::<f32>() {
                        if k < 3 {
                            c[k] = v;
                        }
                        k += 1;
                    }
                }
                if k == 3 {
                    tri[count] = add_vert(&mut m, &mut dedup, Vec3::new(c[0], c[1], c[2]));
                    count += 1;
                }
                if count == 3 {
                    m.faces.push(vec![tri[0], tri[1], tri[2]]);
                    count = 0;
                }
            }
        }
    } else {
        if bytes.len() < 84 {
            return Err("STL file too short".into());
        }
        let n = u32::from_le_bytes(bytes[80..84].try_into().unwrap()) as usize;
        let need = n.checked_mul(50).and_then(|b| b.checked_add(84)).ok_or("STL file truncated")?;
        if bytes.len() < need {
            return Err("STL file truncated".into());
        }
        m.faces.reserve(n);
        let est_verts = n / 2 + 16;
        m.verts.reserve(est_verts);
        let mut dedup: FastMap<[u32; 3], u32> = FastMap::with_capacity_and_hasher(est_verts, Default::default());
        for rec in bytes[84..need].as_chunks::<50>().0 {
            let v0 = Vec3::new(
                f32::from_le_bytes([rec[12], rec[13], rec[14], rec[15]]),
                f32::from_le_bytes([rec[16], rec[17], rec[18], rec[19]]),
                f32::from_le_bytes([rec[20], rec[21], rec[22], rec[23]]),
            );
            let v1 = Vec3::new(
                f32::from_le_bytes([rec[24], rec[25], rec[26], rec[27]]),
                f32::from_le_bytes([rec[28], rec[29], rec[30], rec[31]]),
                f32::from_le_bytes([rec[32], rec[33], rec[34], rec[35]]),
            );
            let v2 = Vec3::new(
                f32::from_le_bytes([rec[36], rec[37], rec[38], rec[39]]),
                f32::from_le_bytes([rec[40], rec[41], rec[42], rec[43]]),
                f32::from_le_bytes([rec[44], rec[45], rec[46], rec[47]]),
            );
            let a = add_vert(&mut m, &mut dedup, v0);
            let b = add_vert(&mut m, &mut dedup, v1);
            let c = add_vert(&mut m, &mut dedup, v2);
            m.faces.push(vec![a, b, c]);
        }
    }
    m.merge_by_distance(1e-6);
    Ok(m)
}

/// Binary STL, Z-up kept (what slicers expect).
pub fn write(meshes: &[Mesh]) -> Vec<u8> {
    let tri_count: usize = meshes
        .iter()
        .map(|m| m.faces.iter().map(|f| f.len().saturating_sub(2)).sum::<usize>())
        .sum();
    let mut out = Vec::with_capacity(84 + tri_count * 50);
    let mut hdr = [0u8; 84];
    hdr[..18].copy_from_slice(b"ATLAS 3D export   ");
    hdr[80..84].copy_from_slice(&(tri_count as u32).to_le_bytes());
    out.extend_from_slice(&hdr);
    for m in meshes {
        for [a, b, c] in m.triangles() {
            let va = m.verts[a as usize];
            let vb = m.verts[b as usize];
            let vc = m.verts[c as usize];
            let n = (vb - va).cross(vc - va).normalize_or_zero();
            let mut rec = [0u8; 50];
            rec[0..4].copy_from_slice(&n.x.to_le_bytes());
            rec[4..8].copy_from_slice(&n.y.to_le_bytes());
            rec[8..12].copy_from_slice(&n.z.to_le_bytes());
            rec[12..16].copy_from_slice(&va.x.to_le_bytes());
            rec[16..20].copy_from_slice(&va.y.to_le_bytes());
            rec[20..24].copy_from_slice(&va.z.to_le_bytes());
            rec[24..28].copy_from_slice(&vb.x.to_le_bytes());
            rec[28..32].copy_from_slice(&vb.y.to_le_bytes());
            rec[32..36].copy_from_slice(&vb.z.to_le_bytes());
            rec[36..40].copy_from_slice(&vc.x.to_le_bytes());
            rec[40..44].copy_from_slice(&vc.y.to_le_bytes());
            rec[44..48].copy_from_slice(&vc.z.to_le_bytes());
            out.extend_from_slice(&rec);
        }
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
