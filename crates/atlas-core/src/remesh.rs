//! Sparse narrow-band $8^3$-brick SDF and Manifold Dual Contouring remesher.
//!
//! Replaces dense $O(N^3)$ binary Surface Nets with:
//! - [`SparseSdfGrid`]: stores only active $8^3$ (512-float) bricks within a
//!   $\pm 2.5$-voxel narrow band of the surface in a hash-indexed flat arena,
//!   unlocking effective resolutions up to $512^3$ with a tiny RAM footprint.
//! - Defect-tolerant sign evaluation via [`FwnTree`](crate::fwn::FwnTree)
//!   (handles open shells, holes, and self-intersections gracefully).
//! - **Manifold Dual Contouring** (Schaefer, Ju, & Warren, 2007): splits cells
//!   with multiple sign-change sheets into separate manifold vertices (no
//!   non-manifold pinch vertices) and solves a regularized $3\times 3$ SPD QEF
//!   via exact Cholesky factorization to reproduce crisp sharp edges and corners.

use crate::fwn::{closest_point_on_tri, FwnTree};
use crate::mesh::{fast_map_with_capacity, FastHashMap, Mesh};
use glam::{DVec3, Vec3};

/// Edge length (in grid samples) of a single sparse SDF brick.
pub const BRICK_DIM: usize = 8;
/// Total voxels per $8^3$ brick (`512` floats = 2 KiB).
pub const BRICK_VOXELS: usize = BRICK_DIM * BRICK_DIM * BRICK_DIM;

const MAX_GRID_DIM: f32 = 512.0;
const BAND_VOXELS: f32 = 2.5;
const MAX_ACTIVE_BRICKS: usize = 131_072; // 256 MiB hard safety cap
const ORIGIN_PAD_VOXELS: f32 = 3.13;

/// QEF normal-uncertainty regularization $\sigma_n^2$ (Trettner & Kobbelt, 2020):
/// keeps the $3\times 3$ system strictly SPD on flat sheets/creases while
/// preserving >99.7% accuracy on 90° edges and corners.
const QEF_SIGMA_N2: f64 = 0.0025;

// Cube corner offsets: corner index `c = dx | (dy << 1) | (dz << 2)`.
const CORNERS: [(usize, usize, usize); 8] = [
    (0, 0, 0),
    (1, 0, 0),
    (0, 1, 0),
    (1, 1, 0),
    (0, 0, 1),
    (1, 0, 1),
    (0, 1, 1),
    (1, 1, 1),
];

// 12 cell edges grouped by axis: X (0..4), Y (4..8), Z (8..12).
const CELL_EDGES: [(usize, usize); 12] = [
    (0, 1),
    (2, 3),
    (4, 5),
    (6, 7), // X edges
    (0, 2),
    (1, 3),
    (4, 6),
    (5, 7), // Y edges
    (0, 4),
    (1, 5),
    (2, 6),
    (3, 7), // Z edges
];

// 6 cell faces: cyclic corners `(c0, c1, c2, c3)` and corresponding edges
// `(e01, e12, e23, e30)` around each face.
const CELL_FACES: [([usize; 4], [usize; 4]); 6] = [
    ([0, 1, 3, 2], [0, 5, 1, 4]),   // -Z
    ([4, 5, 7, 6], [2, 7, 3, 6]),   // +Z
    ([0, 1, 5, 4], [0, 9, 2, 8]),   // -Y
    ([2, 3, 7, 6], [1, 11, 3, 10]), // +Y
    ([0, 2, 6, 4], [4, 10, 6, 8]),  // -X
    ([1, 3, 7, 5], [5, 11, 7, 9]),  // +X
];

/// Sparse narrow-band signed distance grid backed by $8^3$-voxel bricks in a
/// flat arena. Negative values lie inside the solid; positive values lie outside.
#[derive(Clone, Debug)]
pub struct SparseSdfGrid {
    origin: Vec3,
    voxel: f32,
    dims: [usize; 3],
    band_world: f32,
    bricks: FastHashMap<(i32, i32, i32), usize>,
    brick_coords: Vec<(i32, i32, i32)>,
    arena: Vec<[f32; BRICK_VOXELS]>,
}

#[inline]
fn local_idx(lx: usize, ly: usize, lz: usize) -> usize {
    (lz << 6) | (ly << 3) | lx
}

#[inline]
fn edge_key(x: usize, y: usize, z: usize, axis: u8) -> u64 {
    ((axis as u64) << 48) | ((z as u64) << 32) | ((y as u64) << 16) | (x as u64)
}

#[inline]
fn cell_key(x: usize, y: usize, z: usize) -> u64 {
    ((z as u64) << 32) | ((y as u64) << 16) | (x as u64)
}

#[inline]
fn unpack_cell_key(k: u64) -> (usize, usize, usize) {
    (
        (k & 0xFFFF) as usize,
        ((k >> 16) & 0xFFFF) as usize,
        ((k >> 32) & 0xFFFF) as usize,
    )
}

/// Checks whether `mesh` has balanced directed half-edges (closed & consistently
/// oriented). Closed meshes can safely propagate exact signs within each brick
/// wherever unsigned distance exceeds one voxel.
fn is_watertight_closed(mesh: &Mesh) -> bool {
    let mut balance: FastHashMap<(u32, u32), i32> =
        fast_map_with_capacity(mesh.faces.len().saturating_mul(2));
    let mut edge_count = 0usize;
    for f in &mesh.faces {
        let n = f.len();
        if n < 3 {
            continue;
        }
        for i in 0..n {
            let a = f[i];
            let b = f[if i + 1 < n { i + 1 } else { 0 }];
            if a == b {
                continue;
            }
            let (key, dir) = if a < b { ((a, b), 1) } else { ((b, a), -1) };
            *balance.entry(key).or_insert(0) += dir;
            edge_count += 1;
        }
    }
    edge_count > 0 && balance.values().all(|&b| b == 0)
}

impl SparseSdfGrid {
    /// Build a sparse narrow-band SDF grid around `mesh` at spacing `voxel`.
    pub fn build(mesh: &Mesh, voxel: f32) -> Result<Self, &'static str> {
        if !voxel.is_finite() || voxel <= 0.0 || mesh.verts.iter().any(|v| !v.is_finite()) {
            return Err("Invalid voxel size or mesh");
        }
        let fwn = FwnTree::build(mesh);
        Self::build_with_fwn(mesh, &fwn, voxel)
    }

    /// Build a sparse narrow-band SDF grid using an already constructed [`FwnTree`].
    pub fn build_with_fwn(mesh: &Mesh, fwn: &FwnTree, voxel: f32) -> Result<Self, &'static str> {
        if !voxel.is_finite() || voxel <= 0.0 || mesh.verts.iter().any(|v| !v.is_finite()) {
            return Err("Invalid voxel size or mesh");
        }
        let (lo, hi) = mesh.bounds().ok_or("Empty mesh")?;
        if fwn.is_empty() {
            return Err("Empty mesh");
        }

        let origin = lo - Vec3::splat(voxel * ORIGIN_PAD_VOXELS);
        let extent = (hi - origin) / voxel + Vec3::splat(ORIGIN_PAD_VOXELS);
        if extent.max_element() > MAX_GRID_DIM {
            return Err("Voxel grid too large; increase voxel size");
        }
        let dims = extent.ceil().as_uvec3().to_array().map(|n| n as usize);
        let nbx = dims[0].div_ceil(BRICK_DIM) as i32;
        let nby = dims[1].div_ceil(BRICK_DIM) as i32;
        let nbz = dims[2].div_ceil(BRICK_DIM) as i32;

        let inv_voxel = 1.0 / voxel;
        let band_world = BAND_VOXELS * voxel;
        let far_val = band_world + voxel;
        let brick_half_diag = 3.5 * 3.0f32.sqrt() * voxel + 1e-3 * voxel;
        let brick_cull_r2 = (brick_half_diag + band_world).powi(2);

        let mut bricks: FastHashMap<(i32, i32, i32), usize> = fast_map_with_capacity(256);
        let mut brick_coords: Vec<(i32, i32, i32)> = Vec::new();
        let mut brick_tris: Vec<Vec<u32>> = Vec::new();

        // Phase 1: activate only $8^3$ bricks within the narrow band of triangles.
        for (ti, tri) in fwn.tris().iter().enumerate() {
            let t_min = tri.a.min(tri.b).min(tri.c) - Vec3::splat(band_world);
            let t_max = tri.a.max(tri.b).max(tri.c) + Vec3::splat(band_world);

            let bx0 = (((t_min.x - origin.x) * inv_voxel).floor() as i32)
                .div_euclid(BRICK_DIM as i32)
                .clamp(0, nbx - 1);
            let by0 = (((t_min.y - origin.y) * inv_voxel).floor() as i32)
                .div_euclid(BRICK_DIM as i32)
                .clamp(0, nby - 1);
            let bz0 = (((t_min.z - origin.z) * inv_voxel).floor() as i32)
                .div_euclid(BRICK_DIM as i32)
                .clamp(0, nbz - 1);

            let bx1 = (((t_max.x - origin.x) * inv_voxel).ceil() as i32)
                .div_euclid(BRICK_DIM as i32)
                .clamp(0, nbx - 1);
            let by1 = (((t_max.y - origin.y) * inv_voxel).ceil() as i32)
                .div_euclid(BRICK_DIM as i32)
                .clamp(0, nby - 1);
            let bz1 = (((t_max.z - origin.z) * inv_voxel).ceil() as i32)
                .div_euclid(BRICK_DIM as i32)
                .clamp(0, nbz - 1);

            let plane_half_pad = 3.5 * voxel * (tri.normal.x.abs() + tri.normal.y.abs() + tri.normal.z.abs())
                + band_world
                + 1e-3 * voxel;

            for bz in bz0..=bz1 {
                let cz = origin.z + ((bz * BRICK_DIM as i32) as f32 + 3.5) * voxel;
                for by in by0..=by1 {
                    let cy = origin.y + ((by * BRICK_DIM as i32) as f32 + 3.5) * voxel;
                    for bx in bx0..=bx1 {
                        let cx = origin.x + ((bx * BRICK_DIM as i32) as f32 + 3.5) * voxel;
                        let bc = Vec3::new(cx, cy, cz);
                        if (bc - tri.a).dot(tri.normal).abs() > plane_half_pad {
                            continue;
                        }
                        let (_, d2) = closest_point_on_tri(bc, tri.a, tri.b, tri.c);
                        if d2 > brick_cull_r2 {
                            continue;
                        }
                        let slot = match bricks.get(&(bx, by, bz)) {
                            Some(&s) => s,
                            None => {
                                if bricks.len() >= MAX_ACTIVE_BRICKS {
                                    return Err("Voxel grid too large; increase voxel size");
                                }
                                let s = brick_coords.len();
                                bricks.insert((bx, by, bz), s);
                                brick_coords.push((bx, by, bz));
                                brick_tris.push(Vec::new());
                                s
                            }
                        };
                        brick_tris[slot].push(ti as u32);
                    }
                }
            }
        }

        if brick_coords.is_empty() {
            return Err("No closed surface at this voxel size");
        }

        let watertight = is_watertight_closed(mesh);
        let mut arena = vec![[far_val; BRICK_VOXELS]; brick_coords.len()];
        let tris = fwn.tris();
        let eps_sdf = 1e-6 * voxel;
        let propagate_thresh = 1.05 * voxel;

        if watertight {
            // Phase 2A (Closed mesh): exact unsigned distance from local brick triangles,
            // FWN sign on the 1-voxel surface shell, exact ball-radius BFS propagation elsewhere.
            let mut dists = [0.0f32; BRICK_VOXELS];
            let mut signs = [0i8; BRICK_VOXELS];
            let mut queue = [0u16; BRICK_VOXELS];

            for slot in 0..brick_coords.len() {
                let (bx, by, bz) = brick_coords[slot];
                let base_x = (bx as usize) * BRICK_DIM;
                let base_y = (by as usize) * BRICK_DIM;
                let base_z = (bz as usize) * BRICK_DIM;
                let local_tris = &brick_tris[slot];

                signs.fill(0);
                let mut q_head = 0usize;
                let mut q_tail = 0usize;

                for lz in 0..BRICK_DIM {
                    let gz = base_z + lz;
                    let pz = origin.z + gz as f32 * voxel;
                    for ly in 0..BRICK_DIM {
                        let gy = base_y + ly;
                        let py = origin.y + gy as f32 * voxel;
                        for lx in 0..BRICK_DIM {
                            let gx = base_x + lx;
                            let idx = local_idx(lx, ly, lz);
                            if gx >= dims[0] || gy >= dims[1] || gz >= dims[2] {
                                dists[idx] = far_val;
                                signs[idx] = 1;
                                continue;
                            }
                            let p = Vec3::new(origin.x + gx as f32 * voxel, py, pz);
                            let mut min_d2 = far_val * far_val;
                            for &ti in local_tris {
                                let t = &tris[ti as usize];
                                let (_, d2) = closest_point_on_tri(p, t.a, t.b, t.c);
                                if d2 < min_d2 {
                                    min_d2 = d2;
                                }
                            }
                            let d = min_d2.sqrt();
                            dists[idx] = d;
                            if d <= propagate_thresh {
                                signs[idx] = if fwn.is_inside(p) { -1 } else { 1 };
                                queue[q_tail] = idx as u16;
                                q_tail += 1;
                            }
                        }
                    }
                }

                // Exact sign flood: whenever `dists[v] > voxel`, the segment to any
                // 6-adjacent voxel lies strictly inside the empty ball around `v`.
                let flood = |signs: &mut [i8; BRICK_VOXELS],
                             dists: &[f32; BRICK_VOXELS],
                             queue: &mut [u16; BRICK_VOXELS],
                             q_head: &mut usize,
                             q_tail: &mut usize| {
                    while *q_head < *q_tail {
                        let cur = queue[*q_head] as usize;
                        *q_head += 1;
                        let s = signs[cur];
                        let lx = cur & 7;
                        let ly = (cur >> 3) & 7;
                        let lz = cur >> 6;
                        if lx > 0 {
                            let nb = cur - 1;
                            if signs[nb] == 0 && dists[nb] > propagate_thresh {
                                signs[nb] = s;
                                queue[*q_tail] = nb as u16;
                                *q_tail += 1;
                            }
                        }
                        if lx + 1 < BRICK_DIM {
                            let nb = cur + 1;
                            if signs[nb] == 0 && dists[nb] > propagate_thresh {
                                signs[nb] = s;
                                queue[*q_tail] = nb as u16;
                                *q_tail += 1;
                            }
                        }
                        if ly > 0 {
                            let nb = cur - 8;
                            if signs[nb] == 0 && dists[nb] > propagate_thresh {
                                signs[nb] = s;
                                queue[*q_tail] = nb as u16;
                                *q_tail += 1;
                            }
                        }
                        if ly + 1 < BRICK_DIM {
                            let nb = cur + 8;
                            if signs[nb] == 0 && dists[nb] > propagate_thresh {
                                signs[nb] = s;
                                queue[*q_tail] = nb as u16;
                                *q_tail += 1;
                            }
                        }
                        if lz > 0 {
                            let nb = cur - 64;
                            if signs[nb] == 0 && dists[nb] > propagate_thresh {
                                signs[nb] = s;
                                queue[*q_tail] = nb as u16;
                                *q_tail += 1;
                            }
                        }
                        if lz + 1 < BRICK_DIM {
                            let nb = cur + 64;
                            if signs[nb] == 0 && dists[nb] > propagate_thresh {
                                signs[nb] = s;
                                queue[*q_tail] = nb as u16;
                                *q_tail += 1;
                            }
                        }
                    }
                };

                flood(&mut signs, &dists, &mut queue, &mut q_head, &mut q_tail);

                // Seed any remaining disconnected region in the brick via FWN.
                for idx in 0..BRICK_VOXELS {
                    if signs[idx] == 0 {
                        let lx = idx & 7;
                        let ly = (idx >> 3) & 7;
                        let lz = idx >> 6;
                        let p = Vec3::new(
                            origin.x + (base_x + lx) as f32 * voxel,
                            origin.y + (base_y + ly) as f32 * voxel,
                            origin.z + (base_z + lz) as f32 * voxel,
                        );
                        signs[idx] = if fwn.is_inside(p) { -1 } else { 1 };
                        q_head = 0;
                        q_tail = 1;
                        queue[0] = idx as u16;
                        flood(&mut signs, &dists, &mut queue, &mut q_head, &mut q_tail);
                    }
                }

                let dst = &mut arena[slot];
                for idx in 0..BRICK_VOXELS {
                    let mag = dists[idx].max(eps_sdf);
                    dst[idx] = if signs[idx] < 0 { -mag } else { mag };
                }
            }
        } else {
            // Phase 2B (Open / non-watertight mesh): direct FWN evaluation +
            // sparse frontier expansion along the `w = 0.5` hole-closing surface.
            let mut face_expand_masks = vec![0u8; brick_coords.len()];
            let mut frontier: Vec<usize> = (0..brick_coords.len()).collect();

            let populate_open_brick = |coord: (i32, i32, i32),
                                       local_tris: Option<&[u32]>,
                                       dst: &mut [f32; BRICK_VOXELS]|
             -> u8 {
                let base_x = (coord.0 as usize) * BRICK_DIM;
                let base_y = (coord.1 as usize) * BRICK_DIM;
                let base_z = (coord.2 as usize) * BRICK_DIM;
                // 6 faces: 0:-X, 1:+X, 2:-Y, 3:+Y, 4:-Z, 5:+Z
                let mut face_in = [false; 6];
                let mut face_out = [false; 6];
                let mut face_near = [false; 6];
                let band_sq = far_val * far_val;

                for lz in 0..BRICK_DIM {
                    let gz = base_z + lz;
                    let pz = origin.z + gz as f32 * voxel;
                    for ly in 0..BRICK_DIM {
                        let gy = base_y + ly;
                        let py = origin.y + gy as f32 * voxel;
                        for lx in 0..BRICK_DIM {
                            let gx = base_x + lx;
                            let idx = local_idx(lx, ly, lz);
                            if gx >= dims[0] || gy >= dims[1] || gz >= dims[2] {
                                dst[idx] = far_val;
                                continue;
                            }
                            let p = Vec3::new(origin.x + gx as f32 * voxel, py, pz);
                            let d = if let Some(lt) = local_tris {
                                let mut min_d2 = band_sq;
                                for &ti in lt {
                                    let t = &tris[ti as usize];
                                    let (_, d2) = closest_point_on_tri(p, t.a, t.b, t.c);
                                    if d2 < min_d2 {
                                        min_d2 = d2;
                                    }
                                }
                                min_d2.sqrt()
                            } else {
                                fwn.closest_point_within(p, band_sq)
                                    .map(|cp| cp.dist_sq.sqrt())
                                    .unwrap_or(far_val)
                            };
                            let w = fwn.winding_number(p);
                            let inside = w > 0.5;
                            let near = (w - 0.5).abs() < 0.14;
                            let mag = d.max(eps_sdf);
                            dst[idx] = if inside { -mag } else { mag };

                            let mut mark = |fi: usize| {
                                if inside {
                                    face_in[fi] = true;
                                } else {
                                    face_out[fi] = true;
                                }
                                if near {
                                    face_near[fi] = true;
                                }
                            };
                            if lx == 0 {
                                mark(0);
                            }
                            if lx == BRICK_DIM - 1 {
                                mark(1);
                            }
                            if ly == 0 {
                                mark(2);
                            }
                            if ly == BRICK_DIM - 1 {
                                mark(3);
                            }
                            if lz == 0 {
                                mark(4);
                            }
                            if lz == BRICK_DIM - 1 {
                                mark(5);
                            }
                        }
                    }
                }

                let mut mask = 0u8;
                for fi in 0..6 {
                    if (face_in[fi] && face_out[fi]) || face_near[fi] {
                        mask |= 1 << fi;
                    }
                }
                mask
            };

            for slot in 0..brick_coords.len() {
                let coord = brick_coords[slot];
                face_expand_masks[slot] =
                    populate_open_brick(coord, Some(&brick_tris[slot]), &mut arena[slot]);
            }

            const FACE_DIRS: [(i32, i32, i32); 6] = [
                (-1, 0, 0),
                (1, 0, 0),
                (0, -1, 0),
                (0, 1, 0),
                (0, 0, -1),
                (0, 0, 1),
            ];
            let mut cursor = 0usize;
            while cursor < frontier.len() {
                let slot = frontier[cursor];
                cursor += 1;
                let mask = face_expand_masks[slot];
                if mask == 0 {
                    continue;
                }
                let (bx, by, bz) = brick_coords[slot];
                for (fi, &(dx, dy, dz)) in FACE_DIRS.iter().enumerate() {
                    if (mask & (1 << fi)) == 0 {
                        continue;
                    }
                    let nb = (bx + dx, by + dy, bz + dz);
                    if nb.0 < 0
                        || nb.0 >= nbx
                        || nb.1 < 0
                        || nb.1 >= nby
                        || nb.2 < 0
                        || nb.2 >= nbz
                        || bricks.contains_key(&nb)
                    {
                        continue;
                    }
                    if bricks.len() >= MAX_ACTIVE_BRICKS {
                        return Err("Voxel grid too large; increase voxel size");
                    }
                    let nb_slot = brick_coords.len();
                    bricks.insert(nb, nb_slot);
                    brick_coords.push(nb);
                    arena.push([far_val; BRICK_VOXELS]);
                    let nb_mask = populate_open_brick(nb, None, &mut arena[nb_slot]);
                    face_expand_masks.push(nb_mask);
                    frontier.push(nb_slot);
                }
            }

            // Ensure edge/corner neighbors of any brick carrying sign changes are
            // populated so every 4-cell dual quad around a boundary edge is complete.
            let initial_len = brick_coords.len();
            let mut extra_neighbors: Vec<(i32, i32, i32)> = Vec::new();
            for slot in 0..initial_len {
                let mask = face_expand_masks[slot];
                if mask == 0 {
                    continue;
                }
                let (bx, by, bz) = brick_coords[slot];
                let x_lo = if (mask & (1 << 0)) != 0 { -1 } else { 0 };
                let x_hi = if (mask & (1 << 1)) != 0 { 1 } else { 0 };
                let y_lo = if (mask & (1 << 2)) != 0 { -1 } else { 0 };
                let y_hi = if (mask & (1 << 3)) != 0 { 1 } else { 0 };
                let z_lo = if (mask & (1 << 4)) != 0 { -1 } else { 0 };
                let z_hi = if (mask & (1 << 5)) != 0 { 1 } else { 0 };
                for dz in z_lo..=z_hi {
                    for dy in y_lo..=y_hi {
                        for dx in x_lo..=x_hi {
                            if dx == 0 && dy == 0 && dz == 0 {
                                continue;
                            }
                            let nb = (bx + dx, by + dy, bz + dz);
                            if nb.0 >= 0
                                && nb.0 < nbx
                                && nb.1 >= 0
                                && nb.1 < nby
                                && nb.2 >= 0
                                && nb.2 < nbz
                                && !bricks.contains_key(&nb)
                            {
                                extra_neighbors.push(nb);
                            }
                        }
                    }
                }
            }
            for nb in extra_neighbors {
                if bricks.contains_key(&nb) {
                    continue;
                }
                if bricks.len() >= MAX_ACTIVE_BRICKS {
                    return Err("Voxel grid too large; increase voxel size");
                }
                let nb_slot = brick_coords.len();
                bricks.insert(nb, nb_slot);
                brick_coords.push(nb);
                arena.push([far_val; BRICK_VOXELS]);
                let _ = populate_open_brick(nb, None, &mut arena[nb_slot]);
            }
        }

        // Keep brick iteration order deterministic (Z, Y, X).
        let mut order: Vec<usize> = (0..brick_coords.len()).collect();
        order.sort_unstable_by_key(|&s| {
            let (bx, by, bz) = brick_coords[s];
            (bz, by, bx)
        });
        let mut sorted_coords = Vec::with_capacity(brick_coords.len());
        let mut sorted_arena = Vec::with_capacity(arena.len());
        bricks.clear();
        for (new_slot, &old_slot) in order.iter().enumerate() {
            let c = brick_coords[old_slot];
            bricks.insert(c, new_slot);
            sorted_coords.push(c);
            sorted_arena.push(arena[old_slot]);
        }

        Ok(Self {
            origin,
            voxel,
            dims,
            band_world,
            bricks,
            brick_coords: sorted_coords,
            arena: sorted_arena,
        })
    }

    /// Construct a `SparseSdfGrid` directly from a scalar SDF closure (useful for
    /// analytical surfaces and unit testing thin sheets / multi-sheet cells).
    pub fn from_fn(
        origin: Vec3,
        voxel: f32,
        dims: [usize; 3],
        mut sdf: impl FnMut(Vec3) -> f32,
    ) -> Self {
        let band_world = BAND_VOXELS * voxel;
        let far_val = band_world + voxel;
        let nbx = dims[0].div_ceil(BRICK_DIM);
        let nby = dims[1].div_ceil(BRICK_DIM);
        let nbz = dims[2].div_ceil(BRICK_DIM);
        let mut bricks = fast_map_with_capacity(64);
        let mut brick_coords = Vec::new();
        let mut arena = Vec::new();

        for bz in 0..nbz {
            for by in 0..nby {
                for bx in 0..nbx {
                    let mut buf = [far_val; BRICK_VOXELS];
                    let mut active = false;
                    for lz in 0..BRICK_DIM {
                        let gz = bz * BRICK_DIM + lz;
                        for ly in 0..BRICK_DIM {
                            let gy = by * BRICK_DIM + ly;
                            for lx in 0..BRICK_DIM {
                                let gx = bx * BRICK_DIM + lx;
                                if gx < dims[0] && gy < dims[1] && gz < dims[2] {
                                    let p = origin
                                        + Vec3::new(gx as f32, gy as f32, gz as f32) * voxel;
                                    let v = sdf(p);
                                    if v.abs() <= far_val {
                                        active = true;
                                    }
                                    buf[local_idx(lx, ly, lz)] = v;
                                }
                            }
                        }
                    }
                    if active {
                        let slot = arena.len();
                        let coord = (bx as i32, by as i32, bz as i32);
                        bricks.insert(coord, slot);
                        brick_coords.push(coord);
                        arena.push(buf);
                    }
                }
            }
        }

        Self { origin, voxel, dims, band_world, bricks, brick_coords, arena }
    }

    #[inline]
    pub fn origin(&self) -> Vec3 {
        self.origin
    }

    #[inline]
    pub fn voxel(&self) -> f32 {
        self.voxel
    }

    #[inline]
    pub fn dims(&self) -> [usize; 3] {
        self.dims
    }

    #[inline]
    pub fn active_bricks(&self) -> usize {
        self.arena.len()
    }

    #[inline]
    pub fn total_dense_bricks(&self) -> usize {
        self.dims[0].div_ceil(BRICK_DIM)
            * self.dims[1].div_ceil(BRICK_DIM)
            * self.dims[2].div_ceil(BRICK_DIM)
    }

    /// Approximate RAM footprint (bytes) of the sparse brick arena + index map.
    #[inline]
    pub fn memory_bytes(&self) -> usize {
        self.arena.len() * std::mem::size_of::<[f32; BRICK_VOXELS]>()
            + self.bricks.capacity() * std::mem::size_of::<((i32, i32, i32), usize)>()
    }

    #[inline]
    pub fn world_pos(&self, x: usize, y: usize, z: usize) -> Vec3 {
        self.origin + Vec3::new(x as f32, y as f32, z as f32) * self.voxel
    }

    /// Read the stored SDF sample at integer grid vertex `(x, y, z)`, or `None`
    /// if the brick is outside the active narrow band.
    #[inline]
    pub fn get(&self, x: usize, y: usize, z: usize) -> Option<f32> {
        if x >= self.dims[0] || y >= self.dims[1] || z >= self.dims[2] {
            return None;
        }
        let key = ((x >> 3) as i32, (y >> 3) as i32, (z >> 3) as i32);
        let &slot = self.bricks.get(&key)?;
        Some(self.arena[slot][local_idx(x & 7, y & 7, z & 7)])
    }

    /// Read the SDF sample at `(x, y, z)`, returning `+band_world + voxel` for
    /// unallocated outside-band bricks.
    #[inline]
    pub fn sample(&self, x: usize, y: usize, z: usize) -> f32 {
        self.get(x, y, z).unwrap_or(self.band_world + self.voxel)
    }
}

/// Hermite zero-crossing data on an active sign-changing grid edge.
#[derive(Clone, Copy, Debug)]
struct HermiteEdge {
    pos: Vec3,
    normal: Vec3,
    /// `true` iff the lower-coordinate endpoint is inside (`sdf < 0`).
    inside_at_origin: bool,
}

/// Per-cell dual vertex slots (up to 4 separate manifold components per cell).
#[derive(Clone, Copy)]
struct CellVerts {
    verts: [u32; 4],
    /// 2 bits per local edge `0..12` indexing `verts[0..4]`.
    edge_comp_bits: u32,
}

impl CellVerts {
    #[inline]
    fn vert_for_edge(&self, local_edge: usize) -> u32 {
        let comp = ((self.edge_comp_bits >> (local_edge * 2)) & 3) as usize;
        self.verts[comp]
    }
}

/// Exact $3 \times 3$ Cholesky solver for SPD system $A x = b$, where `a` stores
/// the upper triangle `[a00, a01, a02, a11, a12, a22]`.
#[inline]
fn solve_spd_3x3(a: [f64; 6], b: [f64; 3]) -> Option<[f64; 3]> {
    if a[0] <= 1e-18 {
        return None;
    }
    let l00 = a[0].sqrt();
    let l10 = a[1] / l00;
    let l20 = a[2] / l00;

    let d11 = a[3] - l10 * l10;
    if d11 <= 1e-18 {
        return None;
    }
    let l11 = d11.sqrt();
    let l21 = (a[4] - l20 * l10) / l11;

    let d22 = a[5] - l20 * l20 - l21 * l21;
    if d22 <= 1e-18 {
        return None;
    }
    let l22 = d22.sqrt();

    let y0 = b[0] / l00;
    let y1 = (b[1] - l10 * y0) / l11;
    let y2 = (b[2] - l20 * y0 - l21 * y1) / l22;

    let x2 = y2 / l22;
    let x1 = (y1 - l21 * x2) / l11;
    let x0 = (y0 - l10 * x1 - l20 * x2) / l00;
    if x0.is_finite() && x1.is_finite() && x2.is_finite() {
        Some([x0, x1, x2])
    } else {
        None
    }
}

/// Solve the regularized $3 \times 3$ SPD QEF for one manifold component inside
/// cell `[cell_min, cell_max]` from its incident Hermite crossings `(p_i, n_i)`.
fn solve_cell_qef(
    samples: &[(Vec3, Vec3)],
    cell_min: Vec3,
    cell_max: Vec3,
    voxel: f32,
) -> Vec3 {
    debug_assert!(!samples.is_empty());
    let k = samples.len();
    let mut mass = DVec3::ZERO;
    for &(p, _) in samples {
        mass += p.as_dvec3();
    }
    mass /= k as f64;

    let inv_h = 1.0 / (voxel as f64).max(1e-12);
    let lambda = QEF_SIGMA_N2 * k as f64;
    let mut a = [lambda, 0.0, 0.0, lambda, 0.0, lambda];
    let mut b = [0.0f64; 3];

    for &(p, n_raw) in samples {
        let len2 = n_raw.length_squared();
        if len2 <= 1e-12 {
            continue;
        }
        let n = n_raw.as_dvec3() / (len2 as f64).sqrt();
        let dp = (p.as_dvec3() - mass) * inv_h;
        let rhs = n.dot(dp);

        a[0] += n.x * n.x;
        a[1] += n.x * n.y;
        a[2] += n.x * n.z;
        a[3] += n.y * n.y;
        a[4] += n.y * n.z;
        a[5] += n.z * n.z;

        b[0] += rhs * n.x;
        b[1] += rhs * n.y;
        b[2] += rhs * n.z;
    }

    let solved = if let Some([ux, uy, uz]) = solve_spd_3x3(a, b) {
        let pos = mass + DVec3::new(ux, uy, uz) * (voxel as f64);
        pos.as_vec3()
    } else {
        mass.as_vec3()
    };

    solved.clamp(cell_min, cell_max)
}

/// Decompose a cell's sign-changing local edges (`0..12`) into disjoint
/// manifold boundary cycles (Schaefer-Ju-Warren 2007).
///
/// Uses the symmetric bilinear asymptotic decider on 4-crossing saddle faces so
/// adjacent cells always agree on contour pairings, splitting touching corners
/// and thin sheets into distinct manifold vertices.
///
/// Returns `(num_components, edge_comp)` where `edge_comp[le] ∈ 0..num_components`
/// for sign-changing local edges and `u8::MAX` otherwise.
fn decompose_cell_components(corner_sdf: &[f32; 8]) -> (usize, [u8; 12]) {
    let mut active_edge = [false; 12];
    for (le, &(c0, c1)) in CELL_EDGES.iter().enumerate() {
        active_edge[le] = (corner_sdf[c0] < 0.0) != (corner_sdf[c1] < 0.0);
    }

    // Each active edge belongs to 2 faces, so it gets exactly 2 cycle neighbors.
    let mut adj = [[u8::MAX; 2]; 12];
    let mut deg = [0usize; 12];
    let mut link = |e0: usize, e1: usize| {
        if deg[e0] < 2 {
            adj[e0][deg[e0]] = e1 as u8;
            deg[e0] += 1;
        }
        if deg[e1] < 2 {
            adj[e1][deg[e1]] = e0 as u8;
            deg[e1] += 1;
        }
    };

    for &(fc, fe) in &CELL_FACES {
        let mut cross = [0usize; 4];
        let mut nc = 0usize;
        for &le in &fe {
            if active_edge[le] {
                cross[nc] = le;
                nc += 1;
            }
        }
        match nc {
            0 => {}
            2 => link(cross[0], cross[1]),
            4 => {
                // 4-crossing saddle face: opposite diagonals share sign.
                // `s_in0 * s_in1 > s_out0 * s_out1` iff bilinear saddle is inside.
                let s0 = corner_sdf[fc[0]];
                let s1 = corner_sdf[fc[1]];
                let s2 = corner_sdf[fc[2]];
                let s3 = corner_sdf[fc[3]];
                let c0_in = s0 < 0.0;
                let (prod_in, prod_out) = if c0_in {
                    ((s0 as f64) * (s2 as f64), (s1 as f64) * (s3 as f64))
                } else {
                    ((s1 as f64) * (s3 as f64), (s0 as f64) * (s2 as f64))
                };
                let saddle_inside = prod_in > prod_out;
                // Pair edges around corners whose sign differs from the saddle center.
                // Around fc[0]: (fe[3], fe[0]) and around fc[2]: (fe[1], fe[2]).
                // Around fc[1]: (fe[0], fe[1]) and around fc[3]: (fe[2], fe[3]).
                let pair_around_c0_c2 = c0_in != saddle_inside;
                if pair_around_c0_c2 {
                    link(fe[3], fe[0]);
                    link(fe[1], fe[2]);
                } else {
                    link(fe[0], fe[1]);
                    link(fe[2], fe[3]);
                }
            }
            _ => {}
        }
    }

    let mut comp = [u8::MAX; 12];
    let mut num_comps = 0usize;
    for start in 0..12 {
        if !active_edge[start] || comp[start] != u8::MAX {
            continue;
        }
        let cid = (num_comps.min(3)) as u8;
        num_comps = (num_comps + 1).min(4);
        let mut stack = [0usize; 12];
        let mut sp = 1usize;
        stack[0] = start;
        comp[start] = cid;
        while sp > 0 {
            sp -= 1;
            let cur = stack[sp];
            for &nb in &adj[cur] {
                if nb != u8::MAX {
                    let nb_u = nb as usize;
                    if comp[nb_u] == u8::MAX {
                        comp[nb_u] = cid;
                        stack[sp] = nb_u;
                        sp += 1;
                    }
                }
            }
        }
    }

    (num_comps, comp)
}

/// Compute Hermite edge crossing `(pos, normal)` for a sign-changing grid edge
/// `[p0, p1]` with endpoint SDF values `(s0, s1)`.
fn compute_hermite_crossing(
    fwn: Option<&FwnTree>,
    p0: Vec3,
    p1: Vec3,
    s0: f32,
    s1: f32,
    voxel: f32,
) -> HermiteEdge {
    let inside_at_origin = s0 < 0.0;
    let denom = s1 - s0;
    let t_sdf = if denom.abs() > 1e-12 {
        (-s0 / denom).clamp(0.0, 1.0)
    } else {
        0.5
    };

    if let Some(tree) = fwn {
        // 1. Exact segment-triangle intersection: reproduces razor-sharp planes/creases/corners.
        if let Some((_, hit_pos, hit_norm)) = tree.segment_closest_hit(p0, p1, t_sdf) {
            if hit_norm.length_squared() > 0.5 {
                return HermiteEdge { pos: hit_pos, normal: hit_norm, inside_at_origin };
            }
        }

        // 2. Near-surface fallback (e.g., grazing an edge/vertex): closest triangle normal.
        let pos_lin = p0.lerp(p1, t_sdf);
        if let Some(cp) = tree.closest_point_within(pos_lin, (0.85 * voxel).powi(2)) {
            if cp.normal.length_squared() > 0.5 {
                return HermiteEdge { pos: pos_lin, normal: cp.normal, inside_at_origin };
            }
        }

        // 3. Hole-cap fallback (open mesh far from any triangle): bisect `w(p) = 0.5`
        //    and estimate the smooth outward normal from `-∇w(p)`.
        let mut lo = 0.0f32;
        let mut hi = 1.0f32;
        let lo_in = inside_at_origin;
        for _ in 0..5 {
            let mid = 0.5 * (lo + hi);
            let w_mid = tree.winding_number(p0.lerp(p1, mid));
            if (w_mid > 0.5) == lo_in {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let pos = p0.lerp(p1, 0.5 * (lo + hi));
        let e = 0.25 * voxel;
        let grad = Vec3::new(
            tree.winding_number(pos - Vec3::X * e) - tree.winding_number(pos + Vec3::X * e),
            tree.winding_number(pos - Vec3::Y * e) - tree.winding_number(pos + Vec3::Y * e),
            tree.winding_number(pos - Vec3::Z * e) - tree.winding_number(pos + Vec3::Z * e),
        );
        let fallback_dir = if inside_at_origin { p1 - p0 } else { p0 - p1 };
        let normal = grad.try_normalize().unwrap_or_else(|| fallback_dir.normalize_or_zero());
        return HermiteEdge { pos, normal, inside_at_origin };
    }

    // Pure-SDF fallback (no triangle mesh): linear zero-crossing + edge direction normal.
    let pos = p0.lerp(p1, t_sdf);
    let dir = if inside_at_origin { p1 - p0 } else { p0 - p1 };
    HermiteEdge { pos, normal: dir.normalize_or_zero(), inside_at_origin }
}

/// Extract a Manifold Dual Contouring quad mesh from a [`SparseSdfGrid`],
/// optionally querying `fwn` for exact Hermite surface crossings and normals.
pub fn contour_sparse_grid(
    grid: &SparseSdfGrid,
    fwn: Option<&FwnTree>,
) -> Result<Mesh, &'static str> {
    let [nx, ny, nz] = grid.dims;
    if nx < 2 || ny < 2 || nz < 2 {
        return Err("No closed surface at this voxel size");
    }
    let voxel = grid.voxel;

    let mut edges: FastHashMap<u64, HermiteEdge> = fast_map_with_capacity(grid.active_bricks() * 64);
    let mut edge_list: Vec<(usize, usize, usize, u8)> = Vec::with_capacity(grid.active_bricks() * 64);
    let mut cell_seen: FastHashMap<u64, ()> = fast_map_with_capacity(grid.active_bricks() * 64);
    let mut active_cells: Vec<u64> = Vec::with_capacity(grid.active_bricks() * 64);

    let mut mark_cell = |cx: usize, cy: usize, cz: usize| {
        if cx + 1 < nx && cy + 1 < ny && cz + 1 < nz {
            let ck = cell_key(cx, cy, cz);
            if cell_seen.insert(ck, ()).is_none() {
                active_cells.push(ck);
            }
        }
    };

    // Pass 1: discover all sign-changing edges across active sparse bricks.
    for &(bx, by, bz) in &grid.brick_coords {
        let base_x = (bx as usize) * BRICK_DIM;
        let base_y = (by as usize) * BRICK_DIM;
        let base_z = (bz as usize) * BRICK_DIM;
        let slot = grid.bricks[&(bx, by, bz)];
        let buf = &grid.arena[slot];

        for lz in 0..BRICK_DIM {
            let gz = base_z + lz;
            if gz >= nz {
                break;
            }
            for ly in 0..BRICK_DIM {
                let gy = base_y + ly;
                if gy >= ny {
                    break;
                }
                for lx in 0..BRICK_DIM {
                    let gx = base_x + lx;
                    if gx >= nx {
                        break;
                    }
                    let s0 = buf[local_idx(lx, ly, lz)];
                    let in0 = s0 < 0.0;
                    let p0 = grid.world_pos(gx, gy, gz);

                    // +X edge (only consider edges where both endpoints lie in active bricks)
                    if gx + 1 < nx {
                        let s1_opt = if lx + 1 < BRICK_DIM {
                            Some(buf[local_idx(lx + 1, ly, lz)])
                        } else {
                            grid.get(gx + 1, gy, gz)
                        };
                        if let Some(s1) = s1_opt {
                            if in0 != (s1 < 0.0) {
                                let h = compute_hermite_crossing(
                                    fwn,
                                    p0,
                                    grid.world_pos(gx + 1, gy, gz),
                                    s0,
                                    s1,
                                    voxel,
                                );
                                edges.insert(edge_key(gx, gy, gz, 0), h);
                                edge_list.push((gx, gy, gz, 0));
                                if gy > 0 && gz > 0 {
                                    mark_cell(gx, gy, gz);
                                    mark_cell(gx, gy - 1, gz);
                                    mark_cell(gx, gy - 1, gz - 1);
                                    mark_cell(gx, gy, gz - 1);
                                }
                            }
                        }
                    }

                    // +Y edge
                    if gy + 1 < ny {
                        let s1_opt = if ly + 1 < BRICK_DIM {
                            Some(buf[local_idx(lx, ly + 1, lz)])
                        } else {
                            grid.get(gx, gy + 1, gz)
                        };
                        if let Some(s1) = s1_opt {
                            if in0 != (s1 < 0.0) {
                                let h = compute_hermite_crossing(
                                    fwn,
                                    p0,
                                    grid.world_pos(gx, gy + 1, gz),
                                    s0,
                                    s1,
                                    voxel,
                                );
                                edges.insert(edge_key(gx, gy, gz, 1), h);
                                edge_list.push((gx, gy, gz, 1));
                                if gx > 0 && gz > 0 {
                                    mark_cell(gx, gy, gz);
                                    mark_cell(gx, gy, gz - 1);
                                    mark_cell(gx - 1, gy, gz - 1);
                                    mark_cell(gx - 1, gy, gz);
                                }
                            }
                        }
                    }

                    // +Z edge
                    if gz + 1 < nz {
                        let s1_opt = if lz + 1 < BRICK_DIM {
                            Some(buf[local_idx(lx, ly, lz + 1)])
                        } else {
                            grid.get(gx, gy, gz + 1)
                        };
                        if let Some(s1) = s1_opt {
                            if in0 != (s1 < 0.0) {
                                let h = compute_hermite_crossing(
                                    fwn,
                                    p0,
                                    grid.world_pos(gx, gy, gz + 1),
                                    s0,
                                    s1,
                                    voxel,
                                );
                                edges.insert(edge_key(gx, gy, gz, 2), h);
                                edge_list.push((gx, gy, gz, 2));
                                if gx > 0 && gy > 0 {
                                    mark_cell(gx, gy, gz);
                                    mark_cell(gx - 1, gy, gz);
                                    mark_cell(gx - 1, gy - 1, gz);
                                    mark_cell(gx, gy - 1, gz);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if edge_list.is_empty() {
        return Err("No closed surface at this voxel size");
    }

    // If pure-SDF mode (no mesh), enrich Hermite normals via central SDF differences.
    if fwn.is_none() {
        for &(gx, gy, gz, axis) in &edge_list {
            let ek = edge_key(gx, gy, gz, axis);
            let gx1 = gx + usize::from(axis == 0);
            let gy1 = gy + usize::from(axis == 1);
            let gz1 = gz + usize::from(axis == 2);
            let grad_at = |x: usize, y: usize, z: usize| -> Vec3 {
                let xm = x.saturating_sub(1);
                let xp = (x + 1).min(nx - 1);
                let ym = y.saturating_sub(1);
                let yp = (y + 1).min(ny - 1);
                let zm = z.saturating_sub(1);
                let zp = (z + 1).min(nz - 1);
                Vec3::new(
                    grid.sample(xp, y, z) - grid.sample(xm, y, z),
                    grid.sample(x, yp, z) - grid.sample(x, ym, z),
                    grid.sample(x, y, zp) - grid.sample(x, y, zm),
                )
            };
            let g = grad_at(gx, gy, gz) + grad_at(gx1, gy1, gz1);
            if let Some(n) = g.try_normalize() {
                if let Some(h) = edges.get_mut(&ek) {
                    h.normal = n;
                }
            }
        }
    }

    // Pass 2: Manifold Dual Contouring per active cell (multi-sheet splitting + SPD QEF).
    let mut out = Mesh::default();
    out.verts.reserve(active_cells.len());
    let mut cell_map: FastHashMap<u64, CellVerts> = fast_map_with_capacity(active_cells.len());
    let mut comp_samples: [Vec<(Vec3, Vec3)>; 4] = [
        Vec::with_capacity(6),
        Vec::with_capacity(6),
        Vec::with_capacity(6),
        Vec::with_capacity(6),
    ];

    for ck in active_cells {
        let (cx, cy, cz) = unpack_cell_key(ck);
        let mut corner_sdf = [0.0f32; 8];
        for (ci, &(dx, dy, dz)) in CORNERS.iter().enumerate() {
            corner_sdf[ci] = grid.sample(cx + dx, cy + dy, cz + dz);
        }

        let (num_comps, edge_comp) = decompose_cell_components(&corner_sdf);
        if num_comps == 0 {
            continue;
        }

        for buf in comp_samples.iter_mut().take(num_comps) {
            buf.clear();
        }

        let cell_edge_keys: [u64; 12] = [
            edge_key(cx, cy, cz, 0),
            edge_key(cx, cy + 1, cz, 0),
            edge_key(cx, cy, cz + 1, 0),
            edge_key(cx, cy + 1, cz + 1, 0),
            edge_key(cx, cy, cz, 1),
            edge_key(cx + 1, cy, cz, 1),
            edge_key(cx, cy, cz + 1, 1),
            edge_key(cx + 1, cy, cz + 1, 1),
            edge_key(cx, cy, cz, 2),
            edge_key(cx + 1, cy, cz, 2),
            edge_key(cx, cy + 1, cz, 2),
            edge_key(cx + 1, cy + 1, cz, 2),
        ];

        let mut edge_comp_bits = 0u32;
        for le in 0..12 {
            let cid = edge_comp[le];
            if cid == u8::MAX {
                continue;
            }
            let c_idx = cid as usize;
            edge_comp_bits |= (cid as u32) << (le * 2);
            if let Some(&h) = edges.get(&cell_edge_keys[le]) {
                comp_samples[c_idx].push((h.pos, h.normal));
            }
        }

        let cell_min = grid.world_pos(cx, cy, cz);
        let cell_max = cell_min + Vec3::splat(voxel);
        let mut verts = [u32::MAX; 4];
        for ci in 0..num_comps {
            if comp_samples[ci].is_empty() {
                continue;
            }
            let pos = solve_cell_qef(&comp_samples[ci], cell_min, cell_max, voxel);
            verts[ci] = out.verts.len() as u32;
            out.verts.push(pos);
        }

        cell_map.insert(ck, CellVerts { verts, edge_comp_bits });
    }

    // Pass 3: emit consistently outward-oriented quads (Z-up right-handed winding)
    // across every interior sign-changing grid edge.
    out.faces.reserve(edge_list.len());
    for &(gx, gy, gz, axis) in &edge_list {
        let Some(&h) = edges.get(&edge_key(gx, gy, gz, axis)) else {
            continue;
        };
        let quad_cells: [(usize, usize, usize, usize); 4] = match axis {
            0 => {
                if gy == 0 || gz == 0 || gx + 1 >= nx {
                    continue;
                }
                [
                    (gx, gy, gz, 0),
                    (gx, gy - 1, gz, 1),
                    (gx, gy - 1, gz - 1, 3),
                    (gx, gy, gz - 1, 2),
                ]
            }
            1 => {
                if gx == 0 || gz == 0 || gy + 1 >= ny {
                    continue;
                }
                [
                    (gx, gy, gz, 4),
                    (gx, gy, gz - 1, 6),
                    (gx - 1, gy, gz - 1, 7),
                    (gx - 1, gy, gz, 5),
                ]
            }
            _ => {
                if gx == 0 || gy == 0 || gz + 1 >= nz {
                    continue;
                }
                [
                    (gx, gy, gz, 8),
                    (gx - 1, gy, gz, 9),
                    (gx - 1, gy - 1, gz, 11),
                    (gx, gy - 1, gz, 10),
                ]
            }
        };

        let mut v = [u32::MAX; 4];
        let mut ok = true;
        for (i, &(cx, cy, cz, le)) in quad_cells.iter().enumerate() {
            match cell_map.get(&cell_key(cx, cy, cz)) {
                Some(cv) => {
                    let vid = cv.vert_for_edge(le);
                    if vid == u32::MAX {
                        ok = false;
                        break;
                    }
                    v[i] = vid;
                }
                None => {
                    ok = false;
                    break;
                }
            }
        }
        if !ok || v[0] == v[1] || v[1] == v[2] || v[2] == v[3] || v[3] == v[0] {
            continue;
        }
        if h.inside_at_origin {
            out.faces.push(vec![v[0], v[1], v[2], v[3]]);
        } else {
            out.faces.push(vec![v[3], v[2], v[1], v[0]]);
        }
    }

    if out.faces.is_empty() {
        return Err("No closed surface at this voxel size");
    }
    out.smooth = true;
    Ok(out)
}

/// Remesh `mesh` using a sparse narrow-band $8^3$-brick SDF, Fast Winding Number
/// sign oracle, and Manifold Dual Contouring (sharp-feature QEF).
pub fn remesh_dual_contour(mesh: &Mesh, voxel: f32) -> Result<Mesh, &'static str> {
    if !voxel.is_finite() || voxel <= 0.0 || mesh.verts.iter().any(|v| !v.is_finite()) {
        return Err("Invalid voxel size or mesh");
    }
    let fwn = FwnTree::build(mesh);
    if fwn.is_empty() {
        return Err("Empty mesh");
    }
    let grid = SparseSdfGrid::build_with_fwn(mesh, &fwn, voxel)?;
    contour_sparse_grid(&grid, Some(&fwn))
}

impl Mesh {
    /// Remesh a surface in local units via Sparse Narrow-Band Manifold Dual
    /// Contouring. UVs/masks are discarded. Preserves sharp edges and corners
    /// and tolerates open/defective surfaces via Fast Winding Numbers.
    pub fn voxel_remesh(&self, voxel: f32) -> Result<Mesh, &'static str> {
        remesh_dual_contour(self, voxel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives;
    use std::collections::{HashMap, HashSet};
    use std::time::Instant;

    fn signed_volume(m: &Mesh) -> f32 {
        m.triangles()
            .map(|[a, b, c]| {
                let (va, vb, vc) = (
                    m.verts[a as usize],
                    m.verts[b as usize],
                    m.verts[c as usize],
                );
                va.dot(vb.cross(vc)) / 6.0
            })
            .sum()
    }

    /// Verifies BOTH edge-manifoldness (every undirected edge has exactly 2
    /// incident faces) AND vertex-manifoldness (every vertex's incident faces
    /// form a single connected fan — zero non-manifold pinch vertices!).
    fn assert_strictly_2_manifold_closed(m: &Mesh, label: &str) {
        assert!(!m.faces.is_empty(), "{label}: empty faces");
        let mut edge_faces: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
        let mut vert_faces: Vec<Vec<usize>> = vec![Vec::new(); m.verts.len()];

        for (fi, f) in m.faces.iter().enumerate() {
            let n = f.len();
            assert!(n >= 3, "{label}: degenerate face");
            for i in 0..n {
                let a = f[i];
                let b = f[(i + 1) % n];
                assert_ne!(a, b, "{label}: repeated vertex in face");
                edge_faces.entry(crate::mesh::ekey(a, b)).or_default().push(fi);
                vert_faces[a as usize].push(fi);
            }
        }

        for (&edge, fs) in &edge_faces {
            assert_eq!(
                fs.len(),
                2,
                "{label}: non-manifold or open edge {edge:?} has {} incident faces",
                fs.len()
            );
        }

        // Check every vertex forms ONE connected cycle of incident faces.
        let mut pinch_count = 0usize;
        for (vi, inc) in vert_faces.iter().enumerate() {
            if inc.is_empty() {
                continue;
            }
            let inc_set: HashSet<usize> = inc.iter().copied().collect();
            let mut visited: HashSet<usize> = HashSet::with_capacity(inc.len());
            let mut stack = vec![inc[0]];
            visited.insert(inc[0]);
            while let Some(fi) = stack.pop() {
                let f = &m.faces[fi];
                let n = f.len();
                for i in 0..n {
                    let a = f[i];
                    let b = f[(i + 1) % n];
                    if a == vi as u32 || b == vi as u32 {
                        if let Some(adj) = edge_faces.get(&crate::mesh::ekey(a, b)) {
                            for &nf in adj {
                                if inc_set.contains(&nf) && visited.insert(nf) {
                                    stack.push(nf);
                                }
                            }
                        }
                    }
                }
            }
            if visited.len() != inc_set.len() {
                pinch_count += 1;
            }
        }
        assert_eq!(
            pinch_count, 0,
            "{label}: detected {pinch_count} non-manifold pinch vertices!"
        );
    }

    #[test]
    fn cube_is_closed_outward_and_resolution_changes() {
        let cube = primitives::cube(2.0);
        let coarse = cube.voxel_remesh(0.3).unwrap();
        let fine = cube.voxel_remesh(0.15).unwrap();
        assert!(fine.verts.len() > coarse.verts.len());
        let mut counts = HashMap::new();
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

    #[test]
    fn cube_preserves_crisp_90_degree_edges_and_corners() {
        let cube = primitives::cube(2.0); // [-1, 1]^3, exact volume = 8.0
        let out = remesh_dual_contour(&cube, 0.2).unwrap();
        assert_strictly_2_manifold_closed(&out, "sharp cube");

        // Every vertex must sit accurately on the cube boundary `max(|x|,|y|,|z|) ≈ 1.0`.
        let max_surf_err = out
            .verts
            .iter()
            .map(|p| (p.abs().max_element() - 1.0).abs())
            .fold(0.0f32, f32::max);
        assert!(
            max_surf_err < 0.015,
            "cube vertices should lie on cube faces/edges, max_surf_err={max_surf_err}"
        );

        // All 8 sharp cube corners (±1, ±1, ±1) must be accurately reproduced!
        let mut worst_corner_err = 0.0f32;
        for sx in [-1.0f32, 1.0] {
            for sy in [-1.0f32, 1.0] {
                for sz in [-1.0f32, 1.0] {
                    let corner = Vec3::new(sx, sy, sz);
                    let dist = out
                        .verts
                        .iter()
                        .map(|&v| v.distance(corner))
                        .fold(f32::INFINITY, f32::min);
                    worst_corner_err = worst_corner_err.max(dist);
                }
            }
        }
        assert!(
            worst_corner_err < 0.02,
            "sharp cube corners were rounded off! worst_corner_err={worst_corner_err}"
        );

        // Volume should match 8.0 tightly (Surface Nets rounds corners and loses ~0.2+ volume!).
        let vol = signed_volume(&out);
        assert!((vol - 8.0).abs() < 0.05, "sharp cube volume={vol}, expected ~8.0");

        // Check dihedral angles across sharp edges: adjacent faces across cube edges
        // should meet near 90° (`dot ≈ 0`).
        let mut edge_normals: HashMap<(u32, u32), Vec<Vec3>> = HashMap::new();
        for f in &out.faces {
            let n = out.face_normal(f);
            for i in 0..f.len() {
                edge_normals
                    .entry(crate::mesh::ekey(f[i], f[(i + 1) % f.len()]))
                    .or_default()
                    .push(n);
            }
        }
        let sharp_90_edges = edge_normals
            .values()
            .filter(|ns| ns.len() == 2 && ns[0].dot(ns[1]).abs() < 0.08)
            .count();
        assert!(
            sharp_90_edges >= 48,
            "expected crisp ~90° dihedral edges along cube creases, got only {sharp_90_edges}"
        );
        eprintln!(
            "MDC sharp cube: verts={}, faces={}, vol={vol:.4}, max_surf_err={max_surf_err:.4}, worst_corner_err={worst_corner_err:.4}, sharp_90_edges={sharp_90_edges}",
            out.verts.len(),
            out.faces.len()
        );
    }

    #[test]
    fn high_resolution_sparse_bricks_avoid_dense_blowup() {
        let cube = primitives::cube(2.0);
        let t0 = Instant::now();
        let fwn = FwnTree::build(&cube);
        let grid = SparseSdfGrid::build_with_fwn(&cube, &fwn, 0.015).unwrap();
        let build_ms = t0.elapsed().as_secs_f64() * 1e3;

        let dims = grid.dims();
        let active = grid.active_bricks();
        let dense = grid.total_dense_bricks();
        assert!(dims[0] >= 130 && dims[1] >= 130 && dims[2] >= 130, "dims={dims:?}");
        assert!(
            active * 2 < dense,
            "expected sparse active bricks ({active}) << total dense bricks ({dense})"
        );

        let t1 = Instant::now();
        let mesh = contour_sparse_grid(&grid, Some(&fwn)).unwrap();
        let contour_ms = t1.elapsed().as_secs_f64() * 1e3;
        let vol = signed_volume(&mesh);
        assert!((vol - 8.0).abs() < 0.02, "high-res cube vol={vol}");
        eprintln!(
            "Sparse MDC {}x{}x{}: active_bricks={active}/{dense} ({:.1}%), mem={:.2} MiB, grid={build_ms:.1}ms, contour={contour_ms:.1}ms, quads={}",
            dims[0],
            dims[1],
            dims[2],
            100.0 * active as f64 / dense as f64,
            grid.memory_bytes() as f64 / (1024.0 * 1024.0),
            mesh.faces.len()
        );
    }

    #[test]
    fn open_non_watertight_cube_remeshes_cleanly_via_fwn() {
        // Cube with its +Z face deleted (huge open hole).
        let mut open_cube = primitives::cube(2.0);
        let top = open_cube
            .faces
            .iter()
            .position(|f| open_cube.face_normal(f).z > 0.9)
            .unwrap();
        open_cube.faces.remove(top);

        let out = open_cube.voxel_remesh(0.2).unwrap();
        assert!(out.verts.iter().all(|v| v.is_finite()));
        assert!(!out.faces.is_empty());
        assert_strictly_2_manifold_closed(&out, "open cube remesh");

        // Outward winding -> positive signed volume, bounded near the cube's extents.
        let vol = signed_volume(&out);
        assert!(vol > 3.5 && vol < 8.5, "unexpected open-cube remesh volume: {vol}");
        let (lo, hi) = out.bounds().unwrap();
        assert!(lo.min_element() > -1.25 && hi.max_element() < 1.25, "bounds={lo:?}..{hi:?}");
        eprintln!(
            "Open-cube FWN remesh: verts={}, faces={}, vol={vol:.3}",
            out.verts.len(),
            out.faces.len()
        );
    }

    #[test]
    fn touching_corners_and_thin_sheet_produce_zero_pinch_vertices() {
        // 1. Direct synthetic SDF triggering opposite-corner (0x81) & thin-sheet
        //    multi-sheet cells simultaneously!
        let voxel = 0.5;
        let dims = [9, 9, 9];
        // Two cubes meeting strictly at the cell center (0.0, 0.0, 0.0):
        // With origin=-1.75, voxel=0.5, cell (3,3,3) spans [-0.25, 0.25]^3.
        let grid_touch = SparseSdfGrid::from_fn(Vec3::splat(-1.75), voxel, dims, |p| {
            let box_sdf = |c: Vec3, half: Vec3| -> f32 {
                let q = (p - c).abs() - half;
                q.max(Vec3::ZERO).length() + q.max_element().min(0.0)
            };
            // Box A: [-1.1, -0.05]^3 (contains corner (-0.25,-0.25,-0.25) = corner 0 of cell (3,3,3))
            // Box B: [0.05, 1.1]^3   (contains corner (+0.25,+0.25,+0.25) = corner 7 of cell (3,3,3))
            // Every other corner of cell (3,3,3) has mixed signs (+0.25, -0.25, ...) so is OUTSIDE both!
            let da = box_sdf(Vec3::splat(-0.575), Vec3::splat(0.525));
            let db = box_sdf(Vec3::splat(0.575), Vec3::splat(0.525));
            da.min(db)
        });
        // Verify cell (3,3,3) actually hits the exact 0x81 diagonal-corner case!
        let mut c_sdf = [0.0f32; 8];
        for (i, &(dx, dy, dz)) in CORNERS.iter().enumerate() {
            c_sdf[i] = grid_touch.sample(3 + dx, 3 + dy, 3 + dz);
        }
        let (comps, _) = decompose_cell_components(&c_sdf);
        assert_eq!(comps, 2, "touching-corner cell must split into 2 manifold components");

        let out_touch = contour_sparse_grid(&grid_touch, None).unwrap();
        assert_strictly_2_manifold_closed(&out_touch, "touching-corner MDC");
        assert!(signed_volume(&out_touch) > 0.0);

        // 2. Real mesh test: two solid cubes touching along a shared edge/corner
        //    remeshed end-to-end with `voxel_remesh`.
        let mut combined = primitives::cube(1.0);
        combined.transform(glam::Mat4::from_translation(Vec3::splat(-0.52)));
        let mut other = primitives::cube(1.0);
        other.transform(glam::Mat4::from_translation(Vec3::splat(0.52)));
        combined.append(&other);
        let out_mesh = combined.voxel_remesh(0.18).unwrap();
        assert_strictly_2_manifold_closed(&out_mesh, "two-cubes close corners");
        let vol = signed_volume(&out_mesh);
        assert!((vol - 2.0).abs() < 0.15, "two unit cubes vol={vol}, expected ~2.0");

        // 3. Thin-sheet checkerboard edge test (mask with 4-crossing saddle faces):
        let grid_checker = SparseSdfGrid::from_fn(Vec3::splat(-1.75), voxel, dims, |p| {
            let box_sdf = |c: Vec3, half: Vec3| -> f32 {
                let q = (p - c).abs() - half;
                q.max(Vec3::ZERO).length() + q.max_element().min(0.0)
            };
            // Two vertical pillars along Z meeting near (x=0, y=0):
            let da = box_sdf(Vec3::new(-0.575, -0.575, 0.0), Vec3::new(0.525, 0.525, 1.0));
            let db = box_sdf(Vec3::new(0.575, 0.575, 0.0), Vec3::new(0.525, 0.525, 1.0));
            da.min(db)
        });
        let out_checker = contour_sparse_grid(&grid_checker, None).unwrap();
        assert_strictly_2_manifold_closed(&out_checker, "touching-edge saddle MDC");
        assert!(signed_volume(&out_checker) > 0.0);
    }
}
