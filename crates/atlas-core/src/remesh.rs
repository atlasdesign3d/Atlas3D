//! Scan-converted solid occupancy and surface nets. No triangle × volume loop.
use crate::mesh::Mesh;
use glam::Vec3;

impl Mesh {
    /// Remesh a closed surface in local units. UVs/masks are discarded.
    /// The sample budget bounds both memory and extraction time before allocation.
    pub fn voxel_remesh(&self, voxel: f32) -> Result<Mesh, &'static str> {
        if !voxel.is_finite() || voxel <= 0.0 || self.verts.iter().any(|v| !v.is_finite()) {
            return Err("Invalid voxel size or mesh");
        }
        let (lo, hi) = self.bounds().ok_or("Empty mesh")?;
        let origin = lo - Vec3::splat(voxel * 1.73);
        let extent = (hi - origin) / voxel + Vec3::splat(3.0);
        if extent.max_element() > 512.0 {
            return Err("Voxel grid too large; increase voxel size");
        }
        let [nx, ny, nz] = extent.ceil().as_uvec3().to_array().map(|n| n as usize);
        let count = nx * ny * nz;
        if count > 2_000_000 {
            return Err("Voxel grid too large; increase voxel size");
        }
        let sy = nx;
        let sz = nx * ny;
        let inv_voxel = 1.0 / voxel;
        let mut rays = vec![Vec::<f32>::new(); ny * nz];
        for tri in self.triangles() {
            let [a, b, c] = tri.map(|i| (self.verts[i as usize] - origin) * inv_voxel);
            let by = b.y - a.y;
            let bz = b.z - a.z;
            let cy = c.y - a.y;
            let cz = c.z - a.z;
            let det = by * cz - cy * bz;
            if det.abs() < 1e-8 {
                continue;
            }
            let inv_det = 1.0 / det;
            let bx = b.x - a.x;
            let cx = c.x - a.x;
            let du_dy = cz * inv_det;
            let dv_dy = -bz * inv_det;
            let min = a.min(b).min(c).floor().max(Vec3::ZERO);
            let max = a.max(b).max(c).ceil();
            let z0 = min.z as usize;
            let z1 = (max.z as usize).min(nz - 1);
            let y0 = min.y as usize;
            let y1 = (max.y as usize).min(ny - 1);
            for z in z0..=z1 {
                let pz = z as f32 - a.z;
                let u_z = -cy * pz * inv_det;
                let v_z = by * pz * inv_det;
                let row = z * ny;
                for y in y0..=y1 {
                    let py = y as f32 - a.y;
                    let u = py * du_dy + u_z;
                    let v = py * dv_dy + v_z;
                    if u >= 0.0 && v >= 0.0 && u + v <= 1.0 {
                        rays[row + y].push(a.x + u * bx + v * cx);
                    }
                }
            }
        }
        let mut inside = vec![false; count];
        for z in 0..nz {
            let zb = z * sz;
            let row = z * ny;
            for y in 0..ny {
                let hits = &mut rays[row + y];
                if hits.len() < 2 {
                    continue;
                }
                hits.sort_unstable_by(f32::total_cmp);
                hits.dedup_by(|a, b| (*a - *b).abs() < 1e-5);
                let yb = zb + y * sy;
                for pair in hits.as_chunks::<2>().0 {
                    let x0 = pair[0].ceil() as usize;
                    let x1 = (pair[1].floor() as usize).min(nx - 1);
                    if x0 <= x1 {
                        inside[yb + x0..=yb + x1].fill(true);
                    }
                }
            }
        }
        const CORNERS: [(usize, usize, usize); 8] = [
            (0, 0, 0), (1, 0, 0), (0, 1, 0), (1, 1, 0),
            (0, 0, 1), (1, 0, 1), (0, 1, 1), (1, 1, 1),
        ];
        const EDGES: [(usize, usize); 12] = [
            (0, 1), (2, 3), (4, 5), (6, 7),
            (0, 2), (1, 3), (4, 6), (5, 7),
            (0, 4), (1, 5), (2, 6), (3, 7),
        ];
        // Precompute surface-net offset for all 256 corner occupancy masks.
        let mut lut = [Vec3::ZERO; 256];
        for (mask, slot) in lut.iter_mut().enumerate().skip(1).take(254) {
            let mut p = Vec3::ZERO;
            let mut n = 0u32;
            for &(a, b) in &EDGES {
                if ((mask >> a) & 1) != ((mask >> b) & 1) {
                    let (ax, ay, az) = CORNERS[a];
                    let (bx, by, bz) = CORNERS[b];
                    p += Vec3::new((ax + bx) as f32, (ay + by) as f32, (az + bz) as f32) * 0.5;
                    n += 1;
                }
            }
            if n > 0 {
                *slot = p / n as f32;
            }
        }
        let mut cells = vec![u32::MAX; count];
        let mut out = Mesh::default();
        for z in 0..nz - 1 {
            let zb = z * sz;
            let zf = z as f32;
            for y in 0..ny - 1 {
                let yb = zb + y * sy;
                let yf = y as f32;
                for x in 0..nx - 1 {
                    let i = yb + x;
                    let mask = (inside[i] as u8)
                        | ((inside[i + 1] as u8) << 1)
                        | ((inside[i + sy] as u8) << 2)
                        | ((inside[i + sy + 1] as u8) << 3)
                        | ((inside[i + sz] as u8) << 4)
                        | ((inside[i + sz + 1] as u8) << 5)
                        | ((inside[i + sz + sy] as u8) << 6)
                        | ((inside[i + sz + sy + 1] as u8) << 7);
                    if mask == 0 || mask == 255 {
                        continue;
                    }
                    cells[i] = out.verts.len() as u32;
                    out.verts.push(origin + (Vec3::new(x as f32, yf, zf) + lut[mask as usize]) * voxel);
                }
            }
        }
        out.faces.reserve(out.verts.len());
        let mut emit = |flip: bool, r0: usize, r1: usize, r2: usize, r3: usize| {
            let (c0, c1, c2, c3) = (cells[r0], cells[r1], cells[r2], cells[r3]);
            if c0 == u32::MAX || c1 == u32::MAX || c2 == u32::MAX || c3 == u32::MAX {
                return;
            }
            if flip {
                out.faces.push(vec![c3, c2, c1, c0]);
            } else {
                out.faces.push(vec![c0, c1, c2, c3]);
            }
        };
        for z in 1..nz - 1 {
            let zb = z * sz;
            for y in 1..ny - 1 {
                let yb = zb + y * sy;
                for x in 1..nx - 1 {
                    let i = yb + x;
                    let ins_i = inside[i];
                    if ins_i != inside[i + 1] {
                        emit(!ins_i, i, i - sy, i - sy - sz, i - sz);
                    }
                    if ins_i != inside[i + sy] {
                        emit(!ins_i, i, i - sz, i - 1 - sz, i - 1);
                    }
                    if ins_i != inside[i + sz] {
                        emit(!ins_i, i, i - 1, i - 1 - sy, i - sy);
                    }
                }
            }
        }
        if out.faces.is_empty() {
            return Err("No closed surface at this voxel size");
        }
        out.smooth = true;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives;
    #[test]
    fn cube_is_closed_outward_and_resolution_changes() {
        let cube = primitives::cube(2.0);
        let coarse = cube.voxel_remesh(0.3).unwrap();
        let fine = cube.voxel_remesh(0.15).unwrap();
        assert!(fine.verts.len() > coarse.verts.len());
        let mut counts = std::collections::HashMap::new();
        for f in &fine.faces {
            assert!(fine.face_normal(f).dot(fine.face_center(f)) > 0.0);
            for i in 0..f.len() {
                *counts.entry(crate::mesh::ekey(f[i], f[(i + 1) % f.len()])).or_insert(0) += 1;
            }
        }
        assert!(counts.values().all(|&n| n == 2));
        assert!(fine.verts.iter().all(|p| p.abs().max_element() < 1.2));
    }
    #[test]
    fn rejects_bad_sizes_and_budget_without_mutation() {
        let cube = primitives::cube(2.0);
        for size in [0.0, -1.0, f32::NAN, 0.00001] {
            assert!(cube.voxel_remesh(size).is_err());
        }
        assert!(Mesh::default().voxel_remesh(0.1).is_err());
    }
}
