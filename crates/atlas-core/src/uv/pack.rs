//! Skyline Bottom-Left + Rotating Calipers UV island packer.
//!
//! For each UV island:
//! 1. Computes the 2D convex hull via Andrew's monotone chain (`O(k log k)`).
//! 2. Finds the minimum-area bounding box (MABB) rotation via Rotating Calipers
//!    (`O(h)`), aligning diagonal or elongated charts cleanly with the UV axes.
//! 3. Packs all islands into `[0, 1]^2` at a single shared texel scale using
//!    Skyline Bottom-Left / Min-Waste heuristics (testing both 0° and 90°
//!    orientation-preserving rotations) with binary search for the tightest
//!    square container side `S`.

use crate::mesh::Mesh;
use glam::Vec2;

/// Summary metrics returned by the UV packer.
#[derive(Clone, Copy, Debug, Default)]
pub struct PackMetrics {
    /// Number of islands packed.
    pub island_count: usize,
    /// Shared uniform scale applied to world-scale island coordinates (`1 / S`).
    pub scale: f32,
    /// Sum of packed island bounding-box areas divided by `1.0` (atlas area).
    pub bbox_utilization: f32,
    /// Effective normalized padding applied around each island border.
    pub effective_margin: f32,
}

#[derive(Clone, Copy, Debug)]
struct Mabb {
    /// Unit X-axis of the oriented bounding box (`cos θ, sin θ`).
    ex: f64,
    ey: f64,
    /// Minimum corner in the rotated `(e, n)` frame.
    lo_x: f64,
    lo_y: f64,
    /// Non-degenerate width and height in the rotated frame.
    w: f64,
    h: f64,
}

#[derive(Clone, Copy, Debug)]
struct Placement {
    /// Bottom-left corner of the padded box in `[0, 1]^2`.
    x: f64,
    y: f64,
    /// Whether the island was rotated +90° CCW (`(lx, ly) -> (h - ly, lx)`).
    rot90: bool,
}

#[derive(Clone, Copy, Debug)]
struct SkyNode {
    x: f64,
    y: f64,
    w: f64,
}

#[derive(Clone, Copy, Debug)]
enum Heuristic {
    BottomLeft,
    MinWaste,
}

/// 2D cross product `(b - a) x (c - a)`.
#[inline]
fn cross2(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

/// Compute the counter-clockwise 2D convex hull of `pts` using Andrew's
/// monotone chain algorithm.
pub fn convex_hull_2d(pts: &[Vec2]) -> Vec<[f64; 2]> {
    let mut p: Vec<[f64; 2]> = pts
        .iter()
        .filter(|q| q.is_finite())
        .map(|q| [q.x as f64, q.y as f64])
        .collect();
    if p.is_empty() {
        return Vec::new();
    }
    p.sort_unstable_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));

    // Deduplicate near-identical points.
    let mut uniq: Vec<[f64; 2]> = Vec::with_capacity(p.len());
    for q in p {
        if let Some(&last) = uniq.last() {
            let dx = q[0] - last[0];
            let dy = q[1] - last[1];
            if dx * dx + dy * dy <= 1e-18 {
                continue;
            }
        }
        uniq.push(q);
    }
    if uniq.len() <= 2 {
        return uniq;
    }

    let mut lower: Vec<[f64; 2]> = Vec::with_capacity(uniq.len());
    for &q in &uniq {
        while lower.len() >= 2 && cross2(lower[lower.len() - 2], lower[lower.len() - 1], q) <= 0.0 {
            lower.pop();
        }
        lower.push(q);
    }

    let mut upper: Vec<[f64; 2]> = Vec::with_capacity(uniq.len());
    for &q in uniq.iter().rev() {
        while upper.len() >= 2 && cross2(upper[upper.len() - 2], upper[upper.len() - 1], q) <= 0.0 {
            upper.pop();
        }
        upper.push(q);
    }

    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

/// Compute the minimum-area bounding box of `pts` via Rotating Calipers on
/// their convex hull. Preserves axis alignment on ties so already-aligned
/// islands do not rotate needlessly.
fn minimum_area_bbox(pts: &[Vec2]) -> Mabb {
    let mut aabb_lo = [f64::MAX; 2];
    let mut aabb_hi = [f64::MIN; 2];
    let mut any = false;
    for &q in pts {
        if q.is_finite() {
            let x = q.x as f64;
            let y = q.y as f64;
            aabb_lo[0] = aabb_lo[0].min(x);
            aabb_lo[1] = aabb_lo[1].min(y);
            aabb_hi[0] = aabb_hi[0].max(x);
            aabb_hi[1] = aabb_hi[1].max(y);
            any = true;
        }
    }
    if !any {
        return Mabb {
            ex: 1.0,
            ey: 0.0,
            lo_x: 0.0,
            lo_y: 0.0,
            w: 1e-6,
            h: 1e-6,
        };
    }

    let mut best = Mabb {
        ex: 1.0,
        ey: 0.0,
        lo_x: aabb_lo[0],
        lo_y: aabb_lo[1],
        w: (aabb_hi[0] - aabb_lo[0]).max(1e-6),
        h: (aabb_hi[1] - aabb_lo[1]).max(1e-6),
    };
    let mut best_area = best.w * best.h;

    let hull = convex_hull_2d(pts);
    let h = hull.len();
    if h < 2 {
        return best;
    }

    if h == 2 {
        let dx = hull[1][0] - hull[0][0];
        let dy = hull[1][1] - hull[0][1];
        let len = (dx * dx + dy * dy).sqrt();
        if len > 1e-12 {
            let ex = dx / len;
            let ey = dy / len;
            let p0x = ex * hull[0][0] + ey * hull[0][1];
            let p0y = -ey * hull[0][0] + ex * hull[0][1];
            let cand = Mabb {
                ex,
                ey,
                lo_x: p0x,
                lo_y: p0y,
                w: len.max(1e-6),
                h: 1e-6,
            };
            if cand.w * cand.h < best_area * (1.0 - 1e-6) {
                return cand;
            }
        }
        return best;
    }

    // Rotating Calipers in O(h): four support indices advance monotonically CCW.
    let dot_e = |p: [f64; 2], ex: f64, ey: f64| p[0] * ex + p[1] * ey;
    let dot_n = |p: [f64; 2], ex: f64, ey: f64| -p[0] * ey + p[1] * ex;

    let mut i_right = 0usize;
    let mut i_top = 0usize;
    let mut i_left = 0usize;

    for i in 0..h {
        let a = hull[i];
        let b = hull[(i + 1) % h];
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let len = (dx * dx + dy * dy).sqrt();
        if len <= 1e-15 {
            continue;
        }
        let ex = dx / len;
        let ey = dy / len;

        if i == 0 {
            let mut max_e = f64::NEG_INFINITY;
            let mut min_e = f64::INFINITY;
            let mut max_n = f64::NEG_INFINITY;
            for (k, &pt) in hull.iter().enumerate() {
                let pe = dot_e(pt, ex, ey);
                let pn = dot_n(pt, ex, ey);
                if pe > max_e {
                    max_e = pe;
                    i_right = k;
                }
                if pe < min_e {
                    min_e = pe;
                    i_left = k;
                }
                if pn > max_n {
                    max_n = pn;
                    i_top = k;
                }
            }
        } else {
            let mut steps = 0usize;
            while steps < h {
                let nxt = (i_right + 1) % h;
                if dot_e(hull[nxt], ex, ey) > dot_e(hull[i_right], ex, ey) {
                    i_right = nxt;
                    steps += 1;
                } else {
                    break;
                }
            }
            steps = 0;
            while steps < h {
                let nxt = (i_top + 1) % h;
                if dot_n(hull[nxt], ex, ey) > dot_n(hull[i_top], ex, ey) {
                    i_top = nxt;
                    steps += 1;
                } else {
                    break;
                }
            }
            steps = 0;
            while steps < h {
                let nxt = (i_left + 1) % h;
                if dot_e(hull[nxt], ex, ey) < dot_e(hull[i_left], ex, ey) {
                    i_left = nxt;
                    steps += 1;
                } else {
                    break;
                }
            }
        }

        let lo_x = dot_e(hull[i_left], ex, ey);
        let hi_x = dot_e(hull[i_right], ex, ey);
        let lo_y = dot_n(a, ex, ey);
        let hi_y = dot_n(hull[i_top], ex, ey);
        let w = (hi_x - lo_x).max(1e-6);
        let ht = (hi_y - lo_y).max(1e-6);
        let area = w * ht;

        if area < best_area * (1.0 - 1e-6) {
            best_area = area;
            best = Mabb {
                ex,
                ey,
                lo_x,
                lo_y,
                w,
                h: ht,
            };
        }
    }

    // Recompute exact bounds across all points in the chosen orientation to
    // prevent any sub-ULP overshoot from convex hull deduplication.
    let mut lo_x = f64::INFINITY;
    let mut hi_x = f64::NEG_INFINITY;
    let mut lo_y = f64::INFINITY;
    let mut hi_y = f64::NEG_INFINITY;
    for &q in pts {
        if q.is_finite() {
            let x = q.x as f64;
            let y = q.y as f64;
            let rx = best.ex * x + best.ey * y;
            let ry = -best.ey * x + best.ex * y;
            lo_x = lo_x.min(rx);
            hi_x = hi_x.max(rx);
            lo_y = lo_y.min(ry);
            hi_y = hi_y.max(ry);
        }
    }
    best.lo_x = lo_x;
    best.lo_y = lo_y;
    best.w = (hi_x - lo_x).max(1e-6);
    best.h = (hi_y - lo_y).max(1e-6);
    best
}

/// Try packing padded rectangles `(w_i / side + 2*pad, h_i / side + 2*pad)` into
/// the unit square `[0, 1]^2` following the given permutation `order` and heuristic.
fn skyline_try_order(
    boxes: &[(f64, f64)],
    order: &[usize],
    inv_side: f64,
    pad2: f64,
    heuristic: Heuristic,
    out: &mut [Placement],
    skyline: &mut Vec<SkyNode>,
) -> bool {
    skyline.clear();
    skyline.push(SkyNode {
        x: 0.0,
        y: 0.0,
        w: 1.0,
    });

    for &idx in order {
        let (raw_w, raw_h) = boxes[idx];
        let rw = raw_w * inv_side + pad2;
        let rh = raw_h * inv_side + pad2;

        let orientations: [(f64, f64, bool); 2] = if (rw - rh).abs() <= 1e-12 {
            [(rw, rh, false), (rw, rh, false)]
        } else {
            [(rw, rh, false), (rh, rw, true)]
        };
        let n_orient = if (rw - rh).abs() <= 1e-12 { 1 } else { 2 };

        let mut best_score = (f64::INFINITY, f64::INFINITY, f64::INFINITY);
        let mut best_pick: Option<(usize, f64, f64, f64, f64, bool)> = None;

        for &(bw, bh, rot90) in &orientations[..n_orient] {
            if bw > 1.0 || bh > 1.0 {
                continue;
            }
            for i in 0..skyline.len() {
                let x = skyline[i].x;
                let right = x + bw;
                if right > 1.0 + 1e-13 {
                    break;
                }
                if right > 1.0 {
                    // Guard against floating overshoot past 1.0.
                    continue;
                }

                // Scan spanned skyline segments to compute max height and wasted area.
                let mut max_y = skyline[i].y;
                let mut j = i;
                while j < skyline.len() && skyline[j].x < right - 1e-12 {
                    if skyline[j].y > max_y {
                        max_y = skyline[j].y;
                    }
                    j += 1;
                }
                let y_top = max_y + bh;
                if y_top > 1.0 {
                    continue;
                }

                let mut waste = 0.0;
                for seg in &skyline[i..j] {
                    let seg_l = seg.x.max(x);
                    let seg_r = (seg.x + seg.w).min(right);
                    let ov = seg_r - seg_l;
                    if ov > 0.0 {
                        waste += ov * (max_y - seg.y);
                    }
                }

                let score = match heuristic {
                    Heuristic::BottomLeft => (y_top, waste, x),
                    Heuristic::MinWaste => (waste, y_top, x),
                };

                if score < best_score {
                    best_score = score;
                    best_pick = Some((i, x, max_y, bw, bh, rot90));
                }
            }
        }

        let Some((pos_i, px, py, bw, bh, rot90)) = best_pick else {
            return false;
        };

        out[idx] = Placement {
            x: px,
            y: py,
            rot90,
        };

        // Insert new skyline segment at `pos_i` and trim/remove overlapped nodes.
        let right = px + bw;
        skyline.insert(
            pos_i,
            SkyNode {
                x: px,
                y: py + bh,
                w: bw,
            },
        );

        let j = pos_i + 1;
        while j < skyline.len() {
            let seg_end = skyline[j].x + skyline[j].w;
            if seg_end <= right + 1e-13 {
                skyline.remove(j);
            } else if skyline[j].x < right {
                skyline[j].x = right;
                skyline[j].w = seg_end - right;
                break;
            } else {
                break;
            }
        }

        // Merge adjacent segments with identical height (conservatively taking max y).
        let mut k = 0;
        while k + 1 < skyline.len() {
            if (skyline[k].y - skyline[k + 1].y).abs() <= 1e-12 {
                skyline[k].y = skyline[k].y.max(skyline[k + 1].y);
                skyline[k].w += skyline[k + 1].w;
                skyline.remove(k + 1);
            } else {
                k += 1;
            }
        }
    }

    true
}

/// Binary-search the tightest square side `S` and compute Skyline placements
/// for all boxes `(w_i, h_i)`.
fn solve_skyline_packing(boxes: &[(f64, f64)], margin: f64) -> (f64, f64, Vec<Placement>) {
    let n = boxes.len();
    if n == 0 {
        return (1.0, 0.0, Vec::new());
    }

    let cols_bound = (n as f64).sqrt().ceil().max(1.0);
    let pad = margin.clamp(0.0, 0.1).min(0.25 / cols_bound);
    let pad2 = 2.0 * pad;

    // Single island fast path: fit directly inside [pad, 1 - pad].
    if n == 1 {
        let (w, h) = boxes[0];
        let avail = (1.0 - pad2).max(1e-6);
        let side = w.max(h).max(1e-6) / avail;
        return (
            side,
            pad,
            vec![Placement {
                x: 0.0,
                y: 0.0,
                rot90: false,
            }],
        );
    }

    // Build candidate sort orders: descending max-side, descending area, descending height.
    let mut ord_max_side: Vec<usize> = (0..n).collect();
    ord_max_side.sort_unstable_by(|&a, &b| {
        let ma = boxes[a].0.max(boxes[a].1);
        let mb = boxes[b].0.max(boxes[b].1);
        mb.total_cmp(&ma)
            .then_with(|| (boxes[b].0 * boxes[b].1).total_cmp(&(boxes[a].0 * boxes[a].1)))
    });

    let mut ord_area: Vec<usize> = (0..n).collect();
    ord_area.sort_unstable_by(|&a, &b| {
        let aa = boxes[a].0 * boxes[a].1;
        let ab = boxes[b].0 * boxes[b].1;
        ab.total_cmp(&aa)
            .then_with(|| boxes[b].0.max(boxes[b].1).total_cmp(&boxes[a].0.max(boxes[a].1)))
    });

    let mut ord_perim: Vec<usize> = (0..n).collect();
    ord_perim.sort_unstable_by(|&a, &b| {
        let pa = boxes[a].0 + boxes[a].1;
        let pb = boxes[b].0 + boxes[b].1;
        pb.total_cmp(&pa)
    });

    // Compute exact analytic lower bound on `S`:
    // 1. Largest island side must fit inside `1 - 2*pad`.
    let avail = (1.0 - pad2).max(1e-6);
    let max_single = boxes
        .iter()
        .map(|&(w, h)| w.max(h))
        .fold(1e-6f64, f64::max);
    let mut lo = max_single / avail;

    // 2. Total padded area <= 1:
    //    sum_wh / S^2 + pad2 * sum_wp / S + n * pad2^2 <= 1
    //    Let c = 1 - n * pad2^2 > 0, u = 1 / S:
    //    sum_wh * u^2 + (pad2 * sum_wp) * u - c <= 0
    let sum_wh: f64 = boxes.iter().map(|&(w, h)| w * h).sum();
    let sum_wp: f64 = boxes.iter().map(|&(w, h)| w + h).sum();
    let c = (1.0 - (n as f64) * pad2 * pad2).max(1e-6);
    let b_term = pad2 * sum_wp;
    let disc = b_term * b_term + 4.0 * sum_wh * c;
    let u_max = (-b_term + disc.sqrt()) / (2.0 * sum_wh.max(1e-18));
    if u_max > 1e-15 {
        lo = lo.max(1.0 / u_max);
    }

    let mut skyline = Vec::with_capacity(64);
    let mut trial = vec![
        Placement {
            x: 0.0,
            y: 0.0,
            rot90: false,
        };
        n
    ];
    let mut best_placements = trial.clone();

    let multi_strategy = n <= 256;
    let mut try_pack = |side: f64, out: &mut [Placement]| -> bool {
        let inv_s = 1.0 / side;
        if skyline_try_order(
            boxes,
            &ord_max_side,
            inv_s,
            pad2,
            Heuristic::BottomLeft,
            out,
            &mut skyline,
        ) {
            return true;
        }
        if multi_strategy {
            if skyline_try_order(
                boxes,
                &ord_area,
                inv_s,
                pad2,
                Heuristic::MinWaste,
                out,
                &mut skyline,
            ) {
                return true;
            }
            if skyline_try_order(
                boxes,
                &ord_perim,
                inv_s,
                pad2,
                Heuristic::BottomLeft,
                out,
                &mut skyline,
            ) {
                return true;
            }
        }
        false
    };

    // Bracket an upper bound `hi` that succeeds.
    let mut hi = lo;
    let mut found = try_pack(hi, &mut best_placements);
    for _ in 0..32 {
        if found {
            break;
        }
        lo = hi;
        hi *= 1.5;
        found = try_pack(hi, &mut best_placements);
    }

    // Fallback safety if numerical issues prevented fitting (should never happen).
    if !found {
        let cols = (n as f64).sqrt().ceil().max(1.0);
        let cell = 1.0 / cols;
        let gap = pad.min(cell * 0.25);
        let scale_cell = (cell - 2.0 * gap) / max_single;
        let side = 1.0 / scale_cell.max(1e-12);
        for (i, slot) in best_placements.iter_mut().enumerate() {
            let col = (i % cols as usize) as f64;
            let row = (i / cols as usize) as f64;
            *slot = Placement {
                x: col * cell,
                y: row * cell,
                rot90: false,
            };
        }
        return (side, gap, best_placements);
    }

    // Binary search between `lo` and `hi`.
    let iters = if multi_strategy { 18 } else { 14 };
    for _ in 0..iters {
        let mid = 0.5 * (lo + hi);
        if try_pack(mid, &mut trial) {
            hi = mid;
            best_placements.copy_from_slice(&trial);
        } else {
            lo = mid;
        }
    }

    // For large island counts, do one final check with the alternative heuristics
    // slightly below `hi` to tighten utilization further.
    if !multi_strategy {
        for (ord, heur) in [
            (&ord_area, Heuristic::MinWaste),
            (&ord_perim, Heuristic::BottomLeft),
        ] {
            let mut l = lo;
            let mut h = hi;
            for _ in 0..6 {
                let mid = 0.5 * (l + h);
                if skyline_try_order(boxes, ord, 1.0 / mid, pad2, heur, &mut trial, &mut skyline) {
                    h = mid;
                    hi = mid;
                    best_placements.copy_from_slice(&trial);
                } else {
                    l = mid;
                }
            }
        }
    }

    (hi, pad, best_placements)
}

/// Apply an island's MABB rotation + Skyline placement + shared uniform scale to a UV point.
#[inline]
fn apply_transform(p: Vec2, mabb: &Mabb, pl: &Placement, inv_side: f64, pad: f64) -> Vec2 {
    let x = if p.is_finite() { p.x as f64 } else { 0.0 };
    let y = if p.is_finite() { p.y as f64 } else { 0.0 };
    let lx = (mabb.ex * x + mabb.ey * y) - mabb.lo_x;
    let ly = (-mabb.ey * x + mabb.ex * y) - mabb.lo_y;
    let (rx, ry) = if pl.rot90 { (mabb.h - ly, lx) } else { (lx, ly) };
    Vec2::new(
        (pl.x + pad + rx * inv_side) as f32,
        (pl.y + pad + ry * inv_side) as f32,
    )
}

/// Pack a slice of independent world-scale UV charts (each chart is a `Vec<Vec2>`)
/// in-place into `[0, 1]^2` while preserving relative texel density across charts.
pub fn pack_uv_charts(charts: &mut [Vec<Vec2>], margin: f32) -> PackMetrics {
    if charts.is_empty() {
        return PackMetrics::default();
    }
    let margin_f64 = if margin.is_finite() {
        (margin as f64).clamp(0.0, 0.1)
    } else {
        0.02
    };

    let mabbs: Vec<Mabb> = charts.iter().map(|pts| minimum_area_bbox(pts)).collect();
    let boxes: Vec<(f64, f64)> = mabbs.iter().map(|m| (m.w, m.h)).collect();

    let (side, pad, placements) = solve_skyline_packing(&boxes, margin_f64);
    let inv_side = 1.0 / side.max(1e-12);

    let mut bbox_area_sum = 0.0f64;
    for ((pts, mabb), pl) in charts.iter_mut().zip(&mabbs).zip(&placements) {
        bbox_area_sum += (mabb.w * inv_side) * (mabb.h * inv_side);
        for q in pts.iter_mut() {
            *q = apply_transform(*q, mabb, pl, inv_side, pad);
        }
    }

    PackMetrics {
        island_count: charts.len(),
        scale: inv_side as f32,
        bbox_utilization: bbox_area_sum as f32,
        effective_margin: pad as f32,
    }
}

/// Pack UV face groups directly on a [`Mesh`], first normalizing each group's
/// UVs to match its 3D surface area (equal texel density across islands), then
/// aligning each group via Rotating Calipers and packing with Skyline Bottom-Left.
pub fn pack_mesh_islands(mesh: &mut Mesh, groups: &[Vec<usize>], margin: f32) -> PackMetrics {
    if groups.is_empty() {
        return PackMetrics::default();
    }
    let margin_f64 = if margin.is_finite() {
        (margin as f64).clamp(0.0, 0.1)
    } else {
        0.02
    };

    if mesh.uvs.len() != mesh.faces.len() {
        mesh.uvs.resize(mesh.faces.len(), Vec::new());
    }

    let mut mabbs = Vec::with_capacity(groups.len());
    let mut island_pts = Vec::new();

    for isl in groups {
        let mut area_3d = 0.0f64;
        let mut area_uv = 0.0f64;
        for &fi in isl {
            let f = &mesh.faces[fi];
            if f.len() < 3 {
                continue;
            }
            mesh.for_each_face_tri(f, |[i0, i1, i2]| {
                let p0 = mesh.verts[f[i0] as usize];
                let p1 = mesh.verts[f[i1] as usize];
                let p2 = mesh.verts[f[i2] as usize];
                area_3d += ((p1 - p0).cross(p2 - p0).length() as f64) * 0.5;
                let u0 = mesh.uv_corner(fi, i0);
                let u1 = mesh.uv_corner(fi, i1);
                let u2 = mesh.uv_corner(fi, i2);
                if u0.is_finite() && u1.is_finite() && u2.is_finite() {
                    area_uv += ((u1 - u0).perp_dot(u2 - u0).abs() as f64) * 0.5;
                }
            });
        }

        let sc = if area_uv > 1e-12 && area_3d > 0.0 {
            (area_3d / area_uv).sqrt() as f32
        } else {
            1.0
        };

        island_pts.clear();
        for &fi in isl {
            let flen = mesh.faces[fi].len();
            let u = &mut mesh.uvs[fi];
            u.resize(flen, Vec2::ZERO);
            for p in u.iter_mut() {
                let q = if p.is_finite() { *p * sc } else { Vec2::ZERO };
                *p = q;
                island_pts.push(q);
            }
        }
        mabbs.push(minimum_area_bbox(&island_pts));
    }

    let boxes: Vec<(f64, f64)> = mabbs.iter().map(|m| (m.w, m.h)).collect();
    let (side, pad, placements) = solve_skyline_packing(&boxes, margin_f64);
    let inv_side = 1.0 / side.max(1e-12);

    let mut bbox_area_sum = 0.0f64;
    for ((isl, mabb), pl) in groups.iter().zip(&mabbs).zip(&placements) {
        bbox_area_sum += (mabb.w * inv_side) * (mabb.h * inv_side);
        for &fi in isl {
            for p in &mut mesh.uvs[fi] {
                *p = apply_transform(*p, mabb, pl, inv_side, pad);
            }
        }
    }

    PackMetrics {
        island_count: groups.len(),
        scale: inv_side as f32,
        bbox_utilization: bbox_area_sum as f32,
        effective_margin: pad as f32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rotate_pts(pts: &[Vec2], angle_rad: f32) -> Vec<Vec2> {
        let (s, c) = angle_rad.sin_cos();
        pts.iter()
            .map(|p| Vec2::new(c * p.x - s * p.y, s * p.x + c * p.y))
            .collect()
    }

    fn poly_area(pts: &[Vec2]) -> f32 {
        let mut a = 0.0f32;
        for i in 0..pts.len() {
            let j = (i + 1) % pts.len();
            a += pts[i].perp_dot(pts[j]);
        }
        (a * 0.5).abs()
    }

    fn chart_bbox(pts: &[Vec2]) -> (Vec2, Vec2) {
        let mut lo = Vec2::splat(f32::MAX);
        let mut hi = Vec2::splat(f32::MIN);
        for &p in pts {
            lo = lo.min(p);
            hi = hi.max(p);
        }
        (lo, hi)
    }

    fn uniform_grid_utilization(charts: &[Vec<Vec2>], margin: f32) -> f32 {
        let n = charts.len();
        let cols = (n as f32).sqrt().ceil();
        let cell = 1.0 / cols;
        let gap = margin.min(cell * 0.25);
        let max_side = charts
            .iter()
            .map(|pts| {
                let (lo, hi) = chart_bbox(pts);
                (hi - lo).max_element()
            })
            .fold(1e-6f32, f32::max);
        let scale = (cell - 2.0 * gap) / max_side;
        charts.iter().map(|pts| poly_area(pts) * scale * scale).sum()
    }

    #[test]
    fn rotating_calipers_shrinks_rotated_strip_bbox() {
        // 8 x 1 rectangle rotated by 37 degrees.
        let rect = vec![
            Vec2::new(0.0, 0.0),
            Vec2::new(8.0, 0.0),
            Vec2::new(8.0, 1.0),
            Vec2::new(0.0, 1.0),
        ];
        let rot = rotate_pts(&rect, 37.0f32.to_radians());
        let (lo, hi) = chart_bbox(&rot);
        let aabb_area = (hi.x - lo.x) * (hi.y - lo.y);
        let mabb = minimum_area_bbox(&rot);
        let mabb_area = (mabb.w * mabb.h) as f32;

        assert!(aabb_area > 30.0, "expected inflated AABB, got {aabb_area}");
        assert!(
            (mabb_area - 8.0).abs() < 1e-4,
            "MABB should recover exact area 8.0, got {mabb_area}"
        );
    }

    #[test]
    fn multi_island_mixed_rotated_l_shaped_packer_beats_grid_dramatically() {
        // Mix of rotated elongated strips, L-shaped concave charts, medium rectangles, and squares.
        let mut charts: Vec<Vec<Vec2>> = Vec::new();
        // 6 rotated strips (different angles and lengths)
        for (i, (w, h, deg)) in [
            (7.0, 1.4, 35.0f32),
            (6.5, 1.2, 52.0),
            (6.0, 1.5, 128.0),
            (5.5, 1.1, 22.0),
            (5.0, 1.3, 67.0),
            (4.5, 1.0, 145.0),
        ]
        .into_iter()
        .enumerate()
        {
            let rect = vec![
                Vec2::ZERO,
                Vec2::new(w, 0.0),
                Vec2::new(w, h),
                Vec2::new(0.0, h),
            ];
            let shift = Vec2::new(i as f32 * 2.0, -(i as f32));
            charts.push(
                rotate_pts(&rect, deg.to_radians())
                    .into_iter()
                    .map(|p| p + shift)
                    .collect(),
            );
        }

        // 2 rotated L-shaped concave charts
        let l_shape = vec![
            Vec2::new(0.0, 0.0),
            Vec2::new(3.0, 0.0),
            Vec2::new(3.0, 1.2),
            Vec2::new(1.2, 1.2),
            Vec2::new(1.2, 3.0),
            Vec2::new(0.0, 3.0),
        ];
        charts.push(rotate_pts(&l_shape, 40.0f32.to_radians()));
        charts.push(rotate_pts(&l_shape, 115.0f32.to_radians()));

        // 8 mixed rectangles & squares
        for (w, h, deg) in [
            (3.2, 2.2, 18.0f32),
            (2.8, 2.4, 73.0),
            (2.5, 1.8, 0.0),
            (2.2, 2.2, 45.0),
            (2.0, 1.5, 30.0),
            (1.8, 1.6, 0.0),
            (1.6, 1.2, 60.0),
            (1.4, 1.4, 15.0),
        ] {
            let rect = vec![
                Vec2::ZERO,
                Vec2::new(w, 0.0),
                Vec2::new(w, h),
                Vec2::new(0.0, h),
            ];
            charts.push(rotate_pts(&rect, deg.to_radians()));
        }

        let margin = 0.005f32;
        let orig_areas: Vec<f32> = charts.iter().map(|c| poly_area(c)).collect();
        let grid_util = uniform_grid_utilization(&charts, margin);

        let metrics = pack_uv_charts(&mut charts, margin);
        assert_eq!(metrics.island_count, charts.len());

        // 1. All UVs strictly inside [margin, 1 - margin].
        for (i, chart) in charts.iter().enumerate() {
            for &p in chart {
                assert!(
                    p.x >= margin - 1e-4
                        && p.x <= 1.0 - margin + 1e-4
                        && p.y >= margin - 1e-4
                        && p.y <= 1.0 - margin + 1e-4,
                    "chart {i} point {p:?} out of bounds for margin {margin}"
                );
            }
        }

        // 2. Zero bounding-box overlap AND respects 2*margin inter-island separation.
        let boxes: Vec<(Vec2, Vec2)> = charts.iter().map(|c| chart_bbox(c)).collect();
        for i in 0..boxes.len() {
            for j in (i + 1)..boxes.len() {
                let (lo_a, hi_a) = boxes[i];
                let (lo_b, hi_b) = boxes[j];
                let sep_x = (lo_b.x - hi_a.x).max(lo_a.x - hi_b.x);
                let sep_y = (lo_b.y - hi_a.y).max(lo_a.y - hi_b.y);
                assert!(
                    sep_x.max(sep_y) >= 2.0 * margin - 2e-4,
                    "charts {i} and {j} overlap or violate margin: sep_x={sep_x}, sep_y={sep_y}"
                );
            }
        }

        // 3. Relative texel density preserved across all charts.
        let scale2 = metrics.scale * metrics.scale;
        for (i, chart) in charts.iter().enumerate() {
            let new_area = poly_area(chart);
            let ratio = new_area / (orig_areas[i] * scale2);
            assert!(
                (ratio - 1.0).abs() < 1e-4,
                "chart {i} area ratio drifted: {ratio}"
            );
        }

        // 4. Texel utilization vastly beats uniform grid (>65% polygon area, >75% bbox area).
        let packed_poly_util: f32 = charts.iter().map(|c| poly_area(c)).sum();
        assert!(
            packed_poly_util > 0.65,
            "expected >65% polygon utilization, got {:.1}% (grid was {:.1}%, bbox util {:.1}%)",
            packed_poly_util * 100.0,
            grid_util * 100.0,
            metrics.bbox_utilization * 100.0
        );
        assert!(
            packed_poly_util > grid_util * 2.5,
            "expected >2.5x improvement over grid: packed {:.1}% vs grid {:.1}%",
            packed_poly_util * 100.0,
            grid_util * 100.0
        );
    }

    #[test]
    fn large_chart_batch_and_edge_cases_pack_cleanly() {
        // Empty and degenerate inputs
        let mut empty: Vec<Vec<Vec2>> = Vec::new();
        assert_eq!(pack_uv_charts(&mut empty, 0.02).island_count, 0);

        let mut degen = vec![
            vec![Vec2::ZERO, Vec2::ZERO, Vec2::ZERO],
            vec![Vec2::new(1.0, 2.0), Vec2::new(3.0, 4.0)],
        ];
        let m_degen = pack_uv_charts(&mut degen, f32::NAN);
        assert_eq!(m_degen.island_count, 2);
        for p in degen.iter().flatten() {
            assert!(p.is_finite() && p.x >= 0.0 && p.x <= 1.0 && p.y >= 0.0 && p.y <= 1.0);
        }

        // 300 mixed-size rotated rectangles (exercises >256 fast path)
        let mut many: Vec<Vec<Vec2>> = Vec::with_capacity(300);
        for i in 0..300usize {
            let w = 1.0 + ((i * 37) % 19) as f32 * 0.25;
            let h = 0.6 + ((i * 53) % 13) as f32 * 0.2;
            let deg = ((i * 29) % 180) as f32;
            let rect = vec![
                Vec2::ZERO,
                Vec2::new(w, 0.0),
                Vec2::new(w, h),
                Vec2::new(0.0, h),
            ];
            many.push(rotate_pts(&rect, deg.to_radians()));
        }
        let margin = 0.002f32;
        let metrics = pack_uv_charts(&mut many, margin);
        assert_eq!(metrics.island_count, 300);
        let boxes: Vec<(Vec2, Vec2)> = many.iter().map(|c| chart_bbox(c)).collect();
        for (i, &(lo, hi)) in boxes.iter().enumerate() {
            assert!(
                lo.x >= -1e-4 && lo.y >= -1e-4 && hi.x <= 1.0001 && hi.y <= 1.0001,
                "chart {i} out of [0,1]: {lo:?}..{hi:?}"
            );
        }
        for i in 0..boxes.len() {
            for j in (i + 1)..boxes.len() {
                let (lo_a, hi_a) = boxes[i];
                let (lo_b, hi_b) = boxes[j];
                let sep_x = (lo_b.x - hi_a.x).max(lo_a.x - hi_b.x);
                let sep_y = (lo_b.y - hi_a.y).max(lo_a.y - hi_b.y);
                assert!(
                    sep_x.max(sep_y) >= 2.0 * metrics.effective_margin - 2e-4,
                    "large batch charts {i} and {j} overlap"
                );
            }
        }
        let poly_util: f32 = many.iter().map(|c| poly_area(c)).sum();
        assert!(
            poly_util > 0.70,
            "300-chart packing utilization too low: {:.1}%",
            poly_util * 100.0
        );
    }
}
