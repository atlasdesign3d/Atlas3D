//! Probabilistic quadric error metrics (Trettner & Kobbelt 2020) and Hoppe O(m) wedge quadrics.
//!
//! # References
//! - P. Trettner & L. Kobbelt, *"Fast and Robust QEF Minimization using Probabilistic Quadrics"*,
//!   Computer Graphics Forum (Eurographics 2020), 39(2), 325–334.
//! - H. Hoppe, *"New Quadric Metric for Simplifying Meshes with Appearance Attributes"*,
//!   IEEE Visualization 1999, 59–66 (with O(m) Schur-complement elimination).

use glam::{DVec2, DVec3};

/// Maximum number of scalar appearance attributes tracked per wedge:
/// channels `0..2` are `(u, v)` and channels `2..6` are RGBA vertex colors `(r, g, b, a)`.
pub const MAX_ATTRS: usize = 6;

/// Symmetric 3x3 probabilistic quadric in `f64` (10 floats):
///
/// $$Q(v) = v^T A v - 2 b^T v + c$$
///
/// where `a` stores the upper triangle of symmetric $A$ in row-major order:
/// `[a00, a01, a02, a11, a12, a22]`.
///
/// For any probabilistic plane with $\sigma_n > 0$, $A = \bar{n}\bar{n}^T + \sigma_n^2 I$
/// is strictly symmetric positive-definite (SPD), allowing exact, branchless $3 \times 3$
/// Cholesky minimization without singular value decomposition.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ProbQuadric {
    /// Symmetric 3x3 matrix `[a00, a01, a02, a11, a12, a22]`.
    pub a: [f64; 6],
    /// Linear term `b` in `v^T A v - 2 b^T v + c`.
    pub b: [f64; 3],
    /// Constant term `c`.
    pub c: f64,
}

impl ProbQuadric {
    /// Additive identity quadric (`Q(v) = 0`).
    pub const ZERO: Self = Self {
        a: [0.0; 6],
        b: [0.0; 3],
        c: 0.0,
    };

    /// Isotropic probabilistic plane quadric (Trettner & Kobbelt 2020):
    ///
    /// - $A = \bar{n}\bar{n}^T + \sigma_n^2 I$
    /// - $b = (\bar{n} \cdot \bar{p})\bar{n} + \sigma_n^2 \bar{p}$
    /// - $c = (\bar{n} \cdot \bar{p})^2 + \sigma_n^2 \|\bar{p}\|^2 + \sigma_p^2 (1 + 3\sigma_n^2)$
    ///
    /// For a single plane, `eval(v)` attains its exact global minimum at `v = p`
    /// with value $\sigma_p^2 (1 + 3\sigma_n^2)$.
    #[inline]
    pub fn from_prob_plane(p: DVec3, n: DVec3, sigma_p: f64, sigma_n: f64) -> Self {
        let len_sq = n.length_squared();
        if !len_sq.is_finite() || len_sq <= 1e-30 || !p.is_finite() {
            return Self::ZERO;
        }
        let n = n / len_sq.sqrt();
        let sn2 = sigma_n * sigma_n;
        let sp2 = sigma_p * sigma_p;
        let np = n.dot(p);
        let p2 = p.length_squared();

        Self {
            a: [
                n.x * n.x + sn2,
                n.x * n.y,
                n.x * n.z,
                n.y * n.y + sn2,
                n.y * n.z,
                n.z * n.z + sn2,
            ],
            b: [
                np * n.x + sn2 * p.x,
                np * n.y + sn2 * p.y,
                np * n.z + sn2 * p.z,
            ],
            c: np * np + sn2 * p2 + sp2 * (1.0 + 3.0 * sn2),
        }
    }

    /// Classical Garland-Heckbert plane quadric ($\sigma_p = \sigma_n = 0$):
    /// $Q(v) = (n \cdot (v - p))^2$.
    ///
    /// Ideal for exact boundary, UV-seam, sharp-crease, and material-border
    /// perpendicular penalty planes.
    #[inline]
    pub fn from_plane(p: DVec3, n: DVec3) -> Self {
        let len_sq = n.length_squared();
        if !len_sq.is_finite() || len_sq <= 1e-30 || !p.is_finite() {
            return Self::ZERO;
        }
        let n = n / len_sq.sqrt();
        let np = n.dot(p);
        Self {
            a: [
                n.x * n.x,
                n.x * n.y,
                n.x * n.z,
                n.y * n.y,
                n.y * n.z,
                n.z * n.z,
            ],
            b: [np * n.x, np * n.y, np * n.z],
            c: np * np,
        }
    }

    /// Isotropic point quadric $Q(v) = w \|v - p\|^2$.
    #[inline]
    pub fn from_point(p: DVec3, weight: f64) -> Self {
        if !weight.is_finite() || weight <= 0.0 || !p.is_finite() {
            return Self::ZERO;
        }
        Self {
            a: [weight, 0.0, 0.0, weight, 0.0, weight],
            b: [weight * p.x, weight * p.y, weight * p.z],
            c: weight * p.length_squared(),
        }
    }

    /// Area-weighted probabilistic plane quadric for triangle `(a, b, c)`
    /// centered at the triangle centroid `(a + b + c) / 3`.
    #[inline]
    pub fn from_triangle(a: DVec3, b: DVec3, c: DVec3, sigma_p: f64, sigma_n: f64) -> Self {
        let cross = (b - a).cross(c - a);
        let cross_len_sq = cross.length_squared();
        if !cross_len_sq.is_finite() || cross_len_sq <= 1e-30 {
            return Self::ZERO;
        }
        let cross_len = cross_len_sq.sqrt();
        let area = 0.5 * cross_len;
        let normal = cross / cross_len;
        let centroid = (a + b + c) * (1.0 / 3.0);
        Self::from_prob_plane(centroid, normal, sigma_p, sigma_n).scale(area)
    }

    /// Sum of two quadrics (`self + other`).
    #[inline]
    pub fn add(&self, other: &Self) -> Self {
        Self {
            a: [
                self.a[0] + other.a[0],
                self.a[1] + other.a[1],
                self.a[2] + other.a[2],
                self.a[3] + other.a[3],
                self.a[4] + other.a[4],
                self.a[5] + other.a[5],
            ],
            b: [
                self.b[0] + other.b[0],
                self.b[1] + other.b[1],
                self.b[2] + other.b[2],
            ],
            c: self.c + other.c,
        }
    }

    /// In-place addition (`*self += *other`).
    #[inline]
    pub fn add_assign(&mut self, other: &Self) {
        for i in 0..6 {
            self.a[i] += other.a[i];
        }
        for i in 0..3 {
            self.b[i] += other.b[i];
        }
        self.c += other.c;
    }

    /// Multiply the entire quadric by a scalar weight.
    #[inline]
    pub fn scale(&self, factor: f64) -> Self {
        Self {
            a: [
                self.a[0] * factor,
                self.a[1] * factor,
                self.a[2] * factor,
                self.a[3] * factor,
                self.a[4] * factor,
                self.a[5] * factor,
            ],
            b: [self.b[0] * factor, self.b[1] * factor, self.b[2] * factor],
            c: self.c * factor,
        }
    }

    /// In-place scalar multiplication.
    #[inline]
    pub fn scale_assign(&mut self, factor: f64) {
        for v in &mut self.a {
            *v *= factor;
        }
        for v in &mut self.b {
            *v *= factor;
        }
        self.c *= factor;
    }

    /// Compute the matrix-vector product $A v$.
    #[inline]
    pub fn mul_vec(&self, v: DVec3) -> DVec3 {
        let [a00, a01, a02, a11, a12, a22] = self.a;
        DVec3::new(
            a00 * v.x + a01 * v.y + a02 * v.z,
            a01 * v.x + a11 * v.y + a12 * v.z,
            a02 * v.x + a12 * v.y + a22 * v.z,
        )
    }

    /// Evaluate $Q(v) = v^T A v - 2 b^T v + c$, clamped $\ge 0$ against floating-point noise.
    #[inline]
    pub fn eval(&self, v: DVec3) -> f64 {
        let av = self.mul_vec(v);
        let b = DVec3::from_array(self.b);
        let q = v.dot(av) - 2.0 * b.dot(v) + self.c;
        if !q.is_finite() {
            f64::INFINITY
        } else if q > 0.0 {
            q
        } else {
            0.0
        }
    }

    /// Exact $3 \times 3$ Cholesky ($A = L L^T$) solver for the global minimizer $A v^* = b$.
    ///
    /// Returns `None` if `A` is singular, not strictly positive-definite (within a
    /// relative pivot tolerance), or yields non-finite coordinates.
    #[inline]
    pub fn minimizer(&self) -> Option<DVec3> {
        let [a00, a01, a02, a11, a12, a22] = self.a;
        let trace = a00 + a11 + a22;
        if !trace.is_finite() || trace <= 0.0 {
            return None;
        }
        // Relative pivot floor rejects rank-deficient classical planes (~1e-16 * trace)
        // while keeping well-conditioned probabilistic quadrics (even with high penalty weights).
        let eps = (trace * 1e-13).max(1e-30);

        if a00 <= eps {
            return None;
        }
        let l00 = a00.sqrt();
        let inv_l00 = 1.0 / l00;
        let l10 = a01 * inv_l00;
        let l20 = a02 * inv_l00;

        let d1 = a11 - l10 * l10;
        if d1 <= eps {
            return None;
        }
        let l11 = d1.sqrt();
        let inv_l11 = 1.0 / l11;
        let l21 = (a12 - l20 * l10) * inv_l11;

        let d2 = a22 - l20 * l20 - l21 * l21;
        if d2 <= eps {
            return None;
        }
        let l22 = d2.sqrt();
        let inv_l22 = 1.0 / l22;

        // Forward substitution: L * y = b
        let [b0, b1, b2] = self.b;
        let y0 = b0 * inv_l00;
        let y1 = (b1 - l10 * y0) * inv_l11;
        let y2 = (b2 - l20 * y0 - l21 * y1) * inv_l22;

        // Back substitution: L^T * x = y
        let x2 = y2 * inv_l22;
        let x1 = (y1 - l21 * x2) * inv_l11;
        let x0 = (y0 - l10 * x1 - l20 * x2) * inv_l00;

        let v = DVec3::new(x0, x1, x2);
        v.is_finite().then_some(v)
    }

    /// Exact minimizer constrained to the line segment `[v0, v1]`.
    #[inline]
    pub fn minimizer_on_segment(&self, v0: DVec3, v1: DVec3) -> DVec3 {
        let d = v1 - v0;
        let ad = self.mul_vec(d);
        let denom = d.dot(ad);
        if denom.is_finite() && denom > 1e-30 {
            let b = DVec3::from_array(self.b);
            let numer = d.dot(b - self.mul_vec(v0));
            let t = (numer / denom).clamp(0.0, 1.0);
            if t.is_finite() {
                return v0 + d * t;
            }
        }
        // Degenerate or flat along segment: pick lowest among midpoint, v0, v1.
        let mid = 0.5 * (v0 + v1);
        let e_mid = self.eval(mid);
        let e0 = self.eval(v0);
        let e1 = self.eval(v1);
        if e0 < e_mid && e0 <= e1 {
            v0
        } else if e1 < e_mid && e1 < e0 {
            v1
        } else {
            mid
        }
    }

    /// Solve for the unconstrained optimal minimizer $v^*$ via exact $3 \times 3$ Cholesky,
    /// falling back to the optimal point on `[v0, v1]` if the system is singular or if
    /// $v^*$ drifts farther than `max_radius_scale * |v1 - v0|` from the segment midpoint.
    #[inline]
    pub fn minimizer_clamped(&self, v0: DVec3, v1: DVec3, max_radius_scale: f64) -> DVec3 {
        let edge_len_sq = (v1 - v0).length_squared();
        let mid = 0.5 * (v0 + v1);
        if edge_len_sq <= 1e-30 {
            return mid;
        }
        let seg_best = self.minimizer_on_segment(v0, v1);
        if let Some(v_opt) = self.minimizer() {
            let scale = max_radius_scale.max(0.5);
            let max_r_sq = scale * scale * edge_len_sq;
            if (v_opt - mid).length_squared() <= max_r_sq {
                let e_opt = self.eval(v_opt);
                let e_seg = self.eval(seg_best);
                if e_opt <= e_seg + 1e-12 * (1.0 + e_seg) {
                    return v_opt;
                }
            }
        }
        seg_best
    }
}

impl std::ops::Add for ProbQuadric {
    type Output = Self;
    #[inline]
    fn add(self, rhs: Self) -> Self {
        ProbQuadric::add(&self, &rhs)
    }
}

impl std::ops::AddAssign for ProbQuadric {
    #[inline]
    fn add_assign(&mut self, rhs: Self) {
        ProbQuadric::add_assign(self, &rhs);
    }
}

impl std::ops::Mul<f64> for ProbQuadric {
    type Output = Self;
    #[inline]
    fn mul(self, rhs: f64) -> Self {
        self.scale(rhs)
    }
}

/// Relative weights of appearance attributes in a [`WedgeQuadric`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AttrWeights {
    /// Weight per UV channel (`u`, `v`) relative to normalized 3D geometric squared error.
    pub uv: f64,
    /// Weight per vertex color channel (`r`, `g`, `b`, `a`) relative to 3D geometric squared error.
    pub vcolor: f64,
}

impl Default for AttrWeights {
    fn default() -> Self {
        Self {
            uv: 0.1,
            vcolor: 0.05,
        }
    }
}

/// Hoppe (1999) $O(m)$ Schur-complement appearance-preserving wedge quadric.
///
/// Tracks a geometric [`ProbQuadric`] together with area-weighted linear attribute planes
/// $a_r(p) = g_r^T p + d_r$ for up to [`MAX_ATTRS`] continuous channels (`u, v, r, g, b, a`)
/// within a single continuous wedge (UV island / material slot) around a vertex.
///
/// Eliminating $\mathbf{a}$ via the exact Schur complement collapses the $(3+m)\times(3+m)$
/// block-arrow system into a single $3 \times 3$ SPD [`ProbQuadric`] solved in $O(m)$ time,
/// and recovers exact optimal interpolated attributes $a_r^*(p^*) = (G_r^T p^* + D_r) / W_r$
/// at the collapsed vertex position $p^*$.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WedgeQuadric {
    /// Pure geometric probabilistic quadric accumulated over this wedge's faces.
    pub geo: ProbQuadric,
    /// Accumulated 3D portion $\sum_{t,r} \omega_{t,r} (g_{t,r}^T p + d_{t,r})^2$ of attribute terms.
    attr_p: ProbQuadric,
    /// Per-channel weighted gradient sum $G_r = \sum_t \omega_{t,r} g_{t,r}$.
    attr_g: [DVec3; MAX_ATTRS],
    /// Per-channel weighted offset sum $D_r = \sum_t \omega_{t,r} d_{t,r}$.
    attr_d: [f64; MAX_ATTRS],
    /// Per-channel total weight $W_r = \sum_t \omega_{t,r}$.
    attr_w: [f64; MAX_ATTRS],
}

impl WedgeQuadric {
    /// Empty zero wedge quadric.
    pub const ZERO: Self = Self {
        geo: ProbQuadric::ZERO,
        attr_p: ProbQuadric::ZERO,
        attr_g: [DVec3::ZERO; MAX_ATTRS],
        attr_d: [0.0; MAX_ATTRS],
        attr_w: [0.0; MAX_ATTRS],
    };

    /// Accumulate a single triangle's area-weighted geometric [`ProbQuadric`] and
    /// linear attribute gradients for optional corner UVs and RGBA vertex colors.
    #[allow(clippy::too_many_arguments)]
    pub fn add_triangle(
        &mut self,
        p0: DVec3,
        p1: DVec3,
        p2: DVec3,
        sigma_p: f64,
        sigma_n: f64,
        uvs: Option<[DVec2; 3]>,
        vcolors: Option<[[f64; 4]; 3]>,
        weights: AttrWeights,
    ) {
        let e1 = p1 - p0;
        let e2 = p2 - p0;
        let n_vec = e1.cross(e2);
        let n_len_sq = n_vec.length_squared();
        if !n_len_sq.is_finite() || n_len_sq <= 1e-30 {
            return;
        }
        let n_len = n_len_sq.sqrt();
        let area = 0.5 * n_len;
        let normal = n_vec / n_len;
        let centroid = (p0 + p1 + p2) * (1.0 / 3.0);

        self.geo
            .add_assign(&ProbQuadric::from_prob_plane(centroid, normal, sigma_p, sigma_n).scale(area));

        let use_uv = uvs.is_some() && weights.uv > 0.0 && weights.uv.is_finite();
        let use_vc = vcolors.is_some() && weights.vcolor > 0.0 && weights.vcolor.is_finite();
        if !use_uv && !use_vc {
            return;
        }

        // Guard against near-collinear sliver triangles whose in-plane attribute gradient blows up.
        let max_e_sq = e1
            .length_squared()
            .max(e2.length_squared())
            .max((p2 - p1).length_squared());
        if max_e_sq <= 1e-30 || n_len_sq <= 1e-10 * max_e_sq * max_e_sq {
            return;
        }

        // Dual basis in the triangle plane:
        //   b1 . e1 = 1, b1 . e2 = 0, b1 . N = 0
        //   b2 . e1 = 0, b2 . e2 = 1, b2 . N = 0
        let inv_n2 = 1.0 / n_len_sq;
        let b1 = e2.cross(n_vec) * inv_n2;
        let b2 = n_vec.cross(e1) * inv_n2;

        if let Some([uv0, uv1, uv2]) = uvs.filter(|_| use_uv) {
            let w_uv = area * weights.uv;
            self.add_attr_channel(0, p0, b1, b2, [uv0.x, uv1.x, uv2.x], w_uv);
            self.add_attr_channel(1, p0, b1, b2, [uv0.y, uv1.y, uv2.y], w_uv);
        }

        if let Some([c0, c1, c2]) = vcolors.filter(|_| use_vc) {
            let w_vc = area * weights.vcolor;
            for ch in 0..4 {
                self.add_attr_channel(2 + ch, p0, b1, b2, [c0[ch], c1[ch], c2[ch]], w_vc);
            }
        }
    }

    #[inline]
    fn add_attr_channel(
        &mut self,
        ch: usize,
        p0: DVec3,
        b1: DVec3,
        b2: DVec3,
        vals: [f64; 3],
        base_weight: f64,
    ) {
        if !vals[0].is_finite() || !vals[1].is_finite() || !vals[2].is_finite() {
            return;
        }
        let g = b1 * (vals[1] - vals[0]) + b2 * (vals[2] - vals[0]);
        let d = vals[0] - g.dot(p0);
        if !g.is_finite() || !d.is_finite() {
            return;
        }
        // Cap extreme gradient energy from stretched/degenerate texels so the 3x3 Hessian stays well-conditioned.
        let g2 = g.length_squared();
        let w = if g2 > 1e8 {
            base_weight * (1e8 / g2)
        } else {
            base_weight
        };
        if w <= 0.0 || !w.is_finite() {
            return;
        }

        // Accumulate w * (g^T p + d)^2 = p^T (w g g^T) p - 2 (-w d g)^T p + w d^2.
        self.attr_p.a[0] += w * g.x * g.x;
        self.attr_p.a[1] += w * g.x * g.y;
        self.attr_p.a[2] += w * g.x * g.z;
        self.attr_p.a[3] += w * g.y * g.y;
        self.attr_p.a[4] += w * g.y * g.z;
        self.attr_p.a[5] += w * g.z * g.z;
        self.attr_p.b[0] -= w * d * g.x;
        self.attr_p.b[1] -= w * d * g.y;
        self.attr_p.b[2] -= w * d * g.z;
        self.attr_p.c += w * d * d;

        self.attr_g[ch] += g * w;
        self.attr_d[ch] += d * w;
        self.attr_w[ch] += w;
    }

    /// Combine two wedge quadrics (`self + other`) belonging to the same continuous attribute region.
    #[inline]
    pub fn add(&self, other: &Self) -> Self {
        let mut out = *self;
        out.add_assign(other);
        out
    }

    /// In-place wedge quadric accumulation.
    #[inline]
    pub fn add_assign(&mut self, other: &Self) {
        self.geo.add_assign(&other.geo);
        self.attr_p.add_assign(&other.attr_p);
        for i in 0..MAX_ATTRS {
            self.attr_g[i] += other.attr_g[i];
            self.attr_d[i] += other.attr_d[i];
            self.attr_w[i] += other.attr_w[i];
        }
    }

    /// Scale all geometric and attribute contributions by `factor`.
    #[inline]
    pub fn scale(&self, factor: f64) -> Self {
        let mut out = Self {
            geo: self.geo.scale(factor),
            attr_p: self.attr_p.scale(factor),
            attr_g: self.attr_g,
            attr_d: self.attr_d,
            attr_w: self.attr_w,
        };
        for i in 0..MAX_ATTRS {
            out.attr_g[i] *= factor;
            out.attr_d[i] *= factor;
            out.attr_w[i] *= factor;
        }
        out
    }

    /// Whether UV attribute channels `(u, v)` have non-zero accumulated weight.
    #[inline]
    pub fn has_uv(&self) -> bool {
        self.attr_w[0] > 1e-30 && self.attr_w[1] > 1e-30
    }

    /// Whether vertex-color attribute channels `(r, g, b, a)` have non-zero accumulated weight.
    #[inline]
    pub fn has_vcolor(&self) -> bool {
        self.attr_w[2] > 1e-30
    }

    /// Exact $O(m)$ Schur-complement 3D quadric $Q_W^{\text{eff}}(p) = \min_{\mathbf{a}} Q_W(p, \mathbf{a})$.
    ///
    /// Because the attribute Schur complement is always symmetric positive semi-definite
    /// (by Cauchy-Schwarz) and `self.geo` is strictly SPD, the resulting [`ProbQuadric`]
    /// remains strictly SPD and additive across independent wedges sharing a vertex.
    #[inline]
    pub fn effective_quadric(&self) -> ProbQuadric {
        let mut q = self.geo.add(&self.attr_p);
        for r in 0..MAX_ATTRS {
            let w = self.attr_w[r];
            if w > 1e-30 {
                let inv_w = 1.0 / w;
                let g = self.attr_g[r];
                let d = self.attr_d[r];
                q.a[0] -= inv_w * g.x * g.x;
                q.a[1] -= inv_w * g.x * g.y;
                q.a[2] -= inv_w * g.x * g.z;
                q.a[3] -= inv_w * g.y * g.y;
                q.a[4] -= inv_w * g.y * g.z;
                q.a[5] -= inv_w * g.z * g.z;
                q.b[0] += inv_w * d * g.x;
                q.b[1] += inv_w * d * g.y;
                q.b[2] += inv_w * d * g.z;
                q.c -= inv_w * d * d;
            }
        }
        q
    }

    /// Optimal attribute value $a_r^*(p) = (G_r^T p + D_r) / W_r$ for channel `r` at 3D point `p`.
    #[inline]
    pub fn optimal_attr(&self, p: DVec3, channel: usize) -> Option<f64> {
        if channel >= MAX_ATTRS {
            return None;
        }
        let w = self.attr_w[channel];
        if w <= 1e-30 {
            return None;
        }
        let val = (self.attr_g[channel].dot(p) + self.attr_d[channel]) / w;
        val.is_finite().then_some(val)
    }

    /// Optimal interpolated UV coordinates `(u*, v*)` at 3D position `p`.
    #[inline]
    pub fn optimal_uv(&self, p: DVec3) -> Option<DVec2> {
        let u = self.optimal_attr(p, 0)?;
        let v = self.optimal_attr(p, 1)?;
        Some(DVec2::new(u, v))
    }

    /// Optimal unclamped RGBA vertex color in `f64` at 3D position `p`.
    #[inline]
    pub fn optimal_vcolor_f64(&self, p: DVec3) -> Option<[f64; 4]> {
        Some([
            self.optimal_attr(p, 2)?,
            self.optimal_attr(p, 3)?,
            self.optimal_attr(p, 4)?,
            self.optimal_attr(p, 5)?,
        ])
    }

    /// Optimal display RGBA vertex color clamped to `[0.0, 1.0]` at 3D position `p`.
    #[inline]
    pub fn optimal_vcolor(&self, p: DVec3) -> Option<[f32; 4]> {
        let c = self.optimal_vcolor_f64(p)?;
        Some([
            c[0].clamp(0.0, 1.0) as f32,
            c[1].clamp(0.0, 1.0) as f32,
            c[2].clamp(0.0, 1.0) as f32,
            c[3].clamp(0.0, 1.0) as f32,
        ])
    }

    /// Combine RGBA channels `2..6` across multiple wedges sharing one vertex
    /// (e.g., on a UV seam where vertex colors are shared per vertex) to compute
    /// the optimal clamped vertex color at `p`.
    pub fn combine_vcolor_channels<'a>(
        wedges: impl IntoIterator<Item = &'a WedgeQuadric>,
        p: DVec3,
    ) -> Option<[f32; 4]> {
        let mut g = [DVec3::ZERO; 4];
        let mut d = [0.0f64; 4];
        let mut w = [0.0f64; 4];
        for wq in wedges {
            for ch in 0..4 {
                g[ch] += wq.attr_g[2 + ch];
                d[ch] += wq.attr_d[2 + ch];
                w[ch] += wq.attr_w[2 + ch];
            }
        }
        let mut out = [0.0f32; 4];
        for ch in 0..4 {
            if w[ch] <= 1e-30 {
                return None;
            }
            let val = (g[ch].dot(p) + d[ch]) / w[ch];
            if !val.is_finite() {
                return None;
            }
            out[ch] = val.clamp(0.0, 1.0) as f32;
        }
        Some(out)
    }

    /// Evaluate the minimum combined geometric + attribute error at `p`
    /// (with attributes chosen optimally via Schur complement).
    #[inline]
    pub fn eval(&self, p: DVec3) -> f64 {
        self.effective_quadric().eval(p)
    }

    /// Evaluate exact combined geometric + attribute error $Q_W(p, \mathbf{a})$
    /// for explicit `uv` and/or `vcolor` values (any omitted attribute uses its optimal value).
    #[inline]
    pub fn eval_with_attrs(
        &self,
        p: DVec3,
        uv: Option<DVec2>,
        vcolor: Option<[f64; 4]>,
    ) -> f64 {
        let mut total = self.effective_quadric().eval(p);
        if let Some(uv) = uv {
            if let Some(u_opt) = self.optimal_attr(p, 0) {
                let du = uv.x - u_opt;
                total += self.attr_w[0] * du * du;
            }
            if let Some(v_opt) = self.optimal_attr(p, 1) {
                let dv = uv.y - v_opt;
                total += self.attr_w[1] * dv * dv;
            }
        }
        if let Some(vc) = vcolor {
            for ch in 0..4 {
                if let Some(c_opt) = self.optimal_attr(p, 2 + ch) {
                    let dc = vc[ch] - c_opt;
                    total += self.attr_w[2 + ch] * dc * dc;
                }
            }
        }
        if total.is_finite() {
            total.max(0.0)
        } else {
            f64::INFINITY
        }
    }
}

impl std::ops::Add for WedgeQuadric {
    type Output = Self;
    #[inline]
    fn add(self, rhs: Self) -> Self {
        WedgeQuadric::add(&self, &rhs)
    }
}

impl std::ops::AddAssign for WedgeQuadric {
    #[inline]
    fn add_assign(&mut self, rhs: Self) {
        WedgeQuadric::add_assign(self, &rhs);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_prob_plane_exact_minimum_at_p() {
        let p = DVec3::new(1.5, -2.25, 3.75);
        let n = DVec3::new(1.0, 2.0, -3.0); // intentionally unnormalized
        let sigma_p = 0.05;
        let sigma_n = 0.1;
        let q = ProbQuadric::from_prob_plane(p, n, sigma_p, sigma_n);

        let v_opt = q.minimizer().expect("single prob plane must be strictly SPD");
        assert!(
            (v_opt - p).length() < 1e-12,
            "minimizer {v_opt} should equal plane point {p}"
        );

        let expected_min = sigma_p * sigma_p * (1.0 + 3.0 * sigma_n * sigma_n);
        let val_at_p = q.eval(p);
        assert!(
            (val_at_p - expected_min).abs() < 1e-12,
            "eval(p) = {val_at_p}, expected {expected_min}"
        );

        // Moving away in any direction strictly increases Q(v).
        for dir in [DVec3::X, DVec3::Y, DVec3::Z, DVec3::new(1.0, -1.0, 0.5)] {
            assert!(q.eval(p + dir * 0.1) > val_at_p + 1e-6);
        }
    }

    #[test]
    fn three_orthogonal_planes_exact_corner_minimizer() {
        let corner = DVec3::new(2.0, -3.0, 5.0);
        // Both classical and probabilistic orthogonal planes intersecting at `corner`
        let q_classic = ProbQuadric::from_plane(corner, DVec3::X)
            + ProbQuadric::from_plane(corner, DVec3::Y)
            + ProbQuadric::from_plane(corner, DVec3::Z);
        let v_classic = q_classic.minimizer().expect("3 orthogonal planes are full-rank");
        assert!((v_classic - corner).length() < 1e-12);
        assert!(q_classic.eval(v_classic) < 1e-14);

        // Offset plane sample points along the orthogonal planes: classical planes recover exact corner.
        let q_offset = ProbQuadric::from_plane(corner + DVec3::new(0.0, 4.0, -2.0), DVec3::X)
            + ProbQuadric::from_plane(corner + DVec3::new(-7.0, 0.0, 3.0), DVec3::Y)
            + ProbQuadric::from_plane(corner + DVec3::new(1.5, -2.5, 0.0), DVec3::Z);
        let v_offset = q_offset.minimizer().expect("3 offset orthogonal planes are full-rank");
        assert!((v_offset - corner).length() < 1e-12);
        assert!(q_offset.eval(v_offset) < 1e-14);

        // Probabilistic planes meeting at `corner` with small sigma_n also recover `corner` accurately.
        let q_prob = ProbQuadric::from_prob_plane(corner, DVec3::X, 0.0, 1e-3)
            + ProbQuadric::from_prob_plane(corner, DVec3::Y, 0.0, 1e-3)
            + ProbQuadric::from_prob_plane(corner, DVec3::Z, 0.0, 1e-3);
        let v_prob = q_prob.minimizer().expect("3 orthogonal prob planes are SPD");
        assert!((v_prob - corner).length() < 1e-12);
    }

    #[test]
    fn spd_cholesky_stability_on_coplanar_and_parallel_planes() {
        // Coplanar planes (rank 1 in classical QEM, strictly SPD in ProbQuadric!)
        let p0 = DVec3::new(0.0, 0.0, 2.0);
        let p1 = DVec3::new(2.0, 0.0, 2.0);
        let p2 = DVec3::new(1.0, 3.0, 2.0);
        let n = DVec3::Z;

        // Classical rank-1 sum must cleanly return None (no NaN or huge explosion)
        let q_classic = ProbQuadric::from_plane(p0, n)
            + ProbQuadric::from_plane(p1, n)
            + ProbQuadric::from_plane(p2, n);
        assert!(q_classic.minimizer().is_none());

        // Probabilistic coplanar planes solve cleanly to exact centroid on the plane!
        let q_prob = ProbQuadric::from_prob_plane(p0, n, 0.0, 1e-3)
            + ProbQuadric::from_prob_plane(p1, n, 0.0, 1e-3)
            + ProbQuadric::from_prob_plane(p2, n, 0.0, 1e-3);
        let v_opt = q_prob.minimizer().expect("coplanar prob planes must stay SPD");
        assert!(v_opt.is_finite());
        let expected_centroid = (p0 + p1 + p2) / 3.0;
        assert!(
            (v_opt - expected_centroid).length() < 1e-10,
            "coplanar minimizer {v_opt} should equal centroid {expected_centroid}"
        );

        // Two parallel opposing planes z = -1 and z = +1 (rank 1 + offset)
        let q_parallel = ProbQuadric::from_prob_plane(DVec3::new(0.0, 0.0, -1.0), DVec3::Z, 0.0, 1e-2)
            + ProbQuadric::from_prob_plane(DVec3::new(0.0, 0.0, 1.0), -DVec3::Z, 0.0, 1e-2);
        let v_mid = q_parallel.minimizer().expect("parallel prob planes must stay SPD");
        assert!(v_mid.is_finite());
        assert!(v_mid.length() < 1e-12, "parallel planes should minimize at origin, got {v_mid}");
    }

    #[test]
    fn area_weighted_triangle_accuracy() {
        // Large triangle (area 50) on z = 0 vs small triangle (area 0.5) on z = 1 (parallel)
        let big = ProbQuadric::from_triangle(
            DVec3::new(0.0, 0.0, 0.0),
            DVec3::new(10.0, 0.0, 0.0),
            DVec3::new(0.0, 10.0, 0.0),
            0.0,
            1e-3,
        );
        let small = ProbQuadric::from_triangle(
            DVec3::new(0.0, 0.0, 1.0),
            DVec3::new(1.0, 0.0, 1.0),
            DVec3::new(0.0, 1.0, 1.0),
            0.0,
            1e-3,
        );
        let combined = big + small;
        let v = combined.minimizer().expect("combined triangles must be SPD");
        // Area-weighted z should be 0.5 / (50.0 + 0.5) ~= 0.009901 (not 0.5!)
        let expected_z = 0.5 / 50.5;
        assert!(
            (v.z - expected_z).abs() < 1e-4,
            "expected area-weighted z ~ {expected_z}, got {}",
            v.z
        );
    }

    #[test]
    fn minimizer_clamped_guards_wild_intersection() {
        // Two nearly parallel classical planes whose exact intersection is 1000 units away
        let q = ProbQuadric::from_plane(DVec3::new(0.0, 0.0, 0.0), DVec3::Z)
            + ProbQuadric::from_plane(DVec3::new(1.0, 0.0, 0.001), DVec3::new(-0.001, 0.0, 1.0))
            + ProbQuadric::from_plane(DVec3::new(0.0, 0.0, 0.0), DVec3::Y);
        let v0 = DVec3::new(0.0, 0.0, 0.0);
        let v1 = DVec3::new(1.0, 0.0, 0.001);
        let clamped = q.minimizer_clamped(v0, v1, 2.0);
        let mid = 0.5 * (v0 + v1);
        assert!((clamped - mid).length() <= 2.0 * (v1 - v0).length() + 1e-9);
    }

    #[test]
    fn wedge_quadric_exact_uv_vcolor_interpolation_and_schur_identity() {
        // Two coplanar triangles forming the unit square [0,1]^2 in XY with linear UV & vcolor.
        let p0 = DVec3::new(0.0, 0.0, 0.0);
        let p1 = DVec3::new(1.0, 0.0, 0.0);
        let p2 = DVec3::new(1.0, 1.0, 0.0);
        let p3 = DVec3::new(0.0, 1.0, 0.0);

        let uv = |p: DVec3| DVec2::new(0.2 + 0.6 * p.x, 0.1 + 0.8 * p.y);
        let vc = |p: DVec3| [p.x, p.y, 0.5 * (p.x + p.y), 1.0];

        let mut wq = WedgeQuadric::ZERO;
        let weights = AttrWeights { uv: 0.5, vcolor: 0.25 };
        wq.add_triangle(
            p0,
            p1,
            p2,
            0.0,
            1e-3,
            Some([uv(p0), uv(p1), uv(p2)]),
            Some([vc(p0), vc(p1), vc(p2)]),
            weights,
        );
        wq.add_triangle(
            p0,
            p2,
            p3,
            0.0,
            1e-3,
            Some([uv(p0), uv(p2), uv(p3)]),
            Some([vc(p0), vc(p2), vc(p3)]),
            weights,
        );

        let query = DVec3::new(0.35, 0.72, 0.0);
        let opt_uv = wq.optimal_uv(query).unwrap();
        let opt_vc = wq.optimal_vcolor_f64(query).unwrap();
        assert!((opt_uv - uv(query)).length() < 1e-12);
        let expected_vc = vc(query);
        for (got, exp) in opt_vc.iter().zip(expected_vc.iter()) {
            assert!((got - exp).abs() < 1e-12);
        }

        // Verify exact completing-the-square Schur identity for arbitrary off-optimal attributes:
        // Q(p, a) - Q_eff(p) == sum_r W_r (a_r - a_r*(p))^2.
        let test_uv = DVec2::new(0.9, 0.2);
        let test_vc = [0.1, 0.8, 0.3, 0.7];
        let e_eff = wq.eval(query);
        let e_full = wq.eval_with_attrs(query, Some(test_uv), Some(test_vc));
        let expected_diff = wq.attr_w[0] * (test_uv.x - opt_uv.x).powi(2)
            + wq.attr_w[1] * (test_uv.y - opt_uv.y).powi(2)
            + (0..4)
                .map(|c| wq.attr_w[2 + c] * (test_vc[c] - opt_vc[c]).powi(2))
                .sum::<f64>();
        assert!(
            ((e_full - e_eff) - expected_diff).abs() < 1e-12,
            "Schur identity mismatch: got {}, expected {}",
            e_full - e_eff,
            expected_diff
        );
    }

    #[test]
    fn wedge_quadric_penalizes_attribute_discontinuity() {
        // Two triangles with DIFFERENT UV gradients along X (piecewise kink at x = 0.5)
        let mut wq = WedgeQuadric::ZERO;
        let weights = AttrWeights { uv: 1.0, vcolor: 0.0 };
        // Left tri: u = 0 at x=0, u = 1 at x=0.5 (du/dx = 2)
        wq.add_triangle(
            DVec3::new(0.0, 0.0, 0.0),
            DVec3::new(0.5, 0.0, 0.0),
            DVec3::new(0.5, 1.0, 0.0),
            0.0,
            1e-3,
            Some([DVec2::new(0.0, 0.0), DVec2::new(1.0, 0.0), DVec2::new(1.0, 1.0)]),
            None,
            weights,
        );
        // Right tri: u = 1 at x=0.5, u = 1 at x=1.0 (du/dx = 0)
        wq.add_triangle(
            DVec3::new(0.5, 0.0, 0.0),
            DVec3::new(1.0, 0.0, 0.0),
            DVec3::new(0.5, 1.0, 0.0),
            0.0,
            1e-3,
            Some([DVec2::new(1.0, 0.0), DVec2::new(1.0, 0.0), DVec2::new(1.0, 1.0)]),
            None,
            weights,
        );

        let eff = wq.effective_quadric();
        // The UV kink line x = 0.5 has zero UV disagreement, whereas moving off x = 0.5 incurs positive UV error!
        let v_opt = eff.minimizer().expect("effective quadric must be SPD");
        assert!(
            (v_opt.x - 0.5).abs() < 1e-3,
            "Schur complement should lock x onto the UV gradient kink x=0.5, got x={}",
            v_opt.x
        );
        assert!(eff.eval(DVec3::new(0.2, 0.5, 0.0)) > eff.eval(v_opt) + 1e-3);
    }
}
