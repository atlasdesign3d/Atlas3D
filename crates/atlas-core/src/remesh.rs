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
        let idx = |x: usize, y: usize, z: usize| (z * ny + y) * nx + x;
        let mut rays = vec![Vec::<f32>::new(); ny * nz];
        for tri in self.triangles() {
            let [a, b, c] = tri.map(|i| (self.verts[i as usize] - origin) / voxel);
            let det = (b.y - a.y) * (c.z - a.z) - (c.y - a.y) * (b.z - a.z);
            if det.abs() < 1e-8 {
                continue;
            }
            let min = a.min(b).min(c).floor().max(Vec3::ZERO);
            let max = a.max(b).max(c).ceil();
            for z in min.z as usize..=(max.z as usize).min(nz - 1) {
                for y in min.y as usize..=(max.y as usize).min(ny - 1) {
                    let py = y as f32 - a.y;
                    let pz = z as f32 - a.z;
                    let u = (py * (c.z - a.z) - (c.y - a.y) * pz) / det;
                    let v = ((b.y - a.y) * pz - py * (b.z - a.z)) / det;
                    if u >= 0.0 && v >= 0.0 && u + v <= 1.0 {
                        rays[z * ny + y].push(a.x + u * (b.x - a.x) + v * (c.x - a.x));
                    }
                }
            }
        }
        let mut inside = vec![false; count];
        for z in 0..nz {
            for y in 0..ny {
                let hits = &mut rays[z * ny + y];
                hits.sort_unstable_by(f32::total_cmp);
                hits.dedup_by(|a, b| (*a - *b).abs() < 1e-5);
                for pair in hits.as_chunks::<2>().0 {
                    for x in (pair[0].ceil() as usize)..=(pair[1].floor() as usize).min(nx - 1) {
                        inside[idx(x, y, z)] = true;
                    }
                }
            }
        }
        let corners = [(0, 0, 0), (1, 0, 0), (0, 1, 0), (1, 1, 0), (0, 0, 1), (1, 0, 1), (0, 1, 1), (1, 1, 1)];
        let edges = [(0, 1), (2, 3), (4, 5), (6, 7), (0, 2), (1, 3), (4, 6), (5, 7), (0, 4), (1, 5), (2, 6), (3, 7)];
        let mut cells = vec![u32::MAX; count];
        let mut out = Mesh::default();
        for z in 0..nz - 1 {
            for y in 0..ny - 1 {
                for x in 0..nx - 1 {
                    let signs = corners.map(|(dx, dy, dz)| inside[idx(x + dx, y + dy, z + dz)]);
                    let mut p = Vec3::ZERO;
                    let mut n = 0;
                    for (a, b) in edges {
                        if signs[a] != signs[b] {
                            let (ax, ay, az) = corners[a];
                            let (bx, by, bz) = corners[b];
                            p += Vec3::new((ax + bx) as f32, (ay + by) as f32, (az + bz) as f32) * 0.5;
                            n += 1;
                        }
                    }
                    if n > 0 {
                        cells[idx(x, y, z)] = out.verts.len() as u32;
                        out.verts.push(origin + (Vec3::new(x as f32, y as f32, z as f32) + p / n as f32) * voxel);
                    }
                }
            }
        }
        for z in 1..nz - 1 {
            for y in 1..ny - 1 {
                for x in 1..nx - 1 {
                    let i = idx(x, y, z);
                    for (other, ring) in [
                        (idx(x + 1, y, z), [i, idx(x, y - 1, z), idx(x, y - 1, z - 1), idx(x, y, z - 1)]),
                        (idx(x, y + 1, z), [i, idx(x, y, z - 1), idx(x - 1, y, z - 1), idx(x - 1, y, z)]),
                        (idx(x, y, z + 1), [i, idx(x - 1, y, z), idx(x - 1, y - 1, z), idx(x, y - 1, z)]),
                    ] {
                        if inside[i] == inside[other] {
                            continue;
                        }
                        let mut face = ring.map(|j| cells[j]).to_vec();
                        if face.contains(&u32::MAX) {
                            continue;
                        }
                        if !inside[i] {
                            face.reverse();
                        }
                        out.faces.push(face);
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
