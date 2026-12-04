//! Unified Substepped XPBD solver & GJK/EPA convex collision detection.
//!
//! Implements:
//! - Pure-Rust GJK + EPA narrowphase collision detection for arbitrary convex shapes
//!   (`Sphere`, `Capsule`, `Box`, `ConvexHull`) with Sutherland-Hodgman box face manifolds.
//! - Substepped Extended Position Based Dynamics (Macklin et al. MIG 2016; Müller et al. SCA 2020)
//!   with exact timestep-independent compliance (`alpha_tilde = alpha / dt^2`) and Lagrange
//!   multiplier accumulation (`d_lambda = (-C - alpha_tilde * lambda) / (sum w_i ||grad C_i||^2 + alpha_tilde)`).
//! - Particle constraints: distance (stretch), non-singular dihedral bending, tetrahedral volume,
//!   closed-mesh global volume, compliant shape matching, and deterministic spatial-hash self-collision.
//! - Rigid-body positional/angular XPBD constraints, contacts with Coulomb friction & restitution,
//!   and ball-socket / distance / hinge joints.

use glam::{Mat3, Quat, Vec3};

// ------------------------------------------------------------------ shapes & transforms

/// Rigid world transform (position + unit quaternion).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    pub pos: Vec3,
    pub rot: Quat,
}

impl Default for Transform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Transform {
    pub const IDENTITY: Self = Self { pos: Vec3::ZERO, rot: Quat::IDENTITY };

    #[inline]
    pub fn new(pos: Vec3, rot: Quat) -> Self {
        Self { pos, rot: rot.normalize() }
    }

    #[inline]
    pub fn from_pos(pos: Vec3) -> Self {
        Self { pos, rot: Quat::IDENTITY }
    }

    #[inline]
    pub fn transform_point(&self, p: Vec3) -> Vec3 {
        self.pos + self.rot * p
    }

    #[inline]
    pub fn transform_dir(&self, d: Vec3) -> Vec3 {
        self.rot * d
    }

    #[inline]
    pub fn inv_transform_dir(&self, d: Vec3) -> Vec3 {
        self.rot.conjugate() * d
    }
}

/// Arbitrary convex collision shape in local space.
#[derive(Clone, Debug, PartialEq)]
pub enum ConvexShape {
    /// Sphere of given radius centered at local origin.
    Sphere { radius: f32 },
    /// Capsule aligned along the local Z axis from `-half_height` to `+half_height`.
    Capsule { half_height: f32, radius: f32 },
    /// Oriented box with given half-extents.
    Box { half_extents: Vec3 },
    /// Convex hull defined by its local-space vertices.
    ConvexHull(Vec<Vec3>),
}

impl ConvexShape {
    /// Convert an existing `physics::Collider` into a `ConvexShape`.
    pub fn from_physics_collider(c: crate::physics::Collider) -> Self {
        match c {
            crate::physics::Collider::Sphere { r } => Self::Sphere { radius: r.max(1e-5) },
            crate::physics::Collider::Box { half } => {
                Self::Box { half_extents: half.max(Vec3::splat(1e-5)) }
            }
        }
    }

    /// Build a `Capsule` shape + world `Transform` from a world-space segment `[a, b]`.
    pub fn from_capsule_segment(a: Vec3, b: Vec3, radius: f32) -> (Self, Transform) {
        let mid = (a + b) * 0.5;
        let ab = b - a;
        let len = ab.length();
        let rot = if len > 1e-6 {
            Quat::from_rotation_arc(Vec3::Z, ab / len)
        } else {
            Quat::IDENTITY
        };
        (
            Self::Capsule { half_height: len * 0.5, radius: radius.max(1e-5) },
            Transform::new(mid, rot),
        )
    }

    /// Support point in local space maximizing `p.dot(dir)`.
    #[inline]
    pub fn support(&self, dir: Vec3) -> Vec3 {
        match self {
            ConvexShape::Sphere { radius } => {
                let len2 = dir.length_squared();
                if len2 > 1e-24 {
                    dir * (*radius / len2.sqrt())
                } else {
                    Vec3::new(*radius, 0.0, 0.0)
                }
            }
            ConvexShape::Capsule { half_height, radius } => {
                let tip_z = if dir.z >= 0.0 { *half_height } else { -*half_height };
                let len2 = dir.length_squared();
                let cap = if len2 > 1e-24 {
                    dir * (*radius / len2.sqrt())
                } else {
                    Vec3::new(*radius, 0.0, 0.0)
                };
                Vec3::new(cap.x, cap.y, cap.z + tip_z)
            }
            ConvexShape::Box { half_extents } => Vec3::new(
                if dir.x >= 0.0 { half_extents.x } else { -half_extents.x },
                if dir.y >= 0.0 { half_extents.y } else { -half_extents.y },
                if dir.z >= 0.0 { half_extents.z } else { -half_extents.z },
            ),
            ConvexShape::ConvexHull(verts) => {
                let mut best = Vec3::ZERO;
                let mut best_dot = f32::NEG_INFINITY;
                for &v in verts {
                    let d = v.dot(dir);
                    if d > best_dot {
                        best_dot = d;
                        best = v;
                    }
                }
                best
            }
        }
    }

    /// Support point in world space given transform `xf`.
    #[inline]
    pub fn support_world(&self, xf: &Transform, world_dir: Vec3) -> Vec3 {
        let local_dir = xf.inv_transform_dir(world_dir);
        xf.transform_point(self.support(local_dir))
    }

    /// World-space AABB `(min, max)`.
    pub fn aabb(&self, xf: &Transform) -> (Vec3, Vec3) {
        let rot = Mat3::from_quat(xf.rot);
        match self {
            ConvexShape::Sphere { radius } => {
                let ext = Vec3::splat(*radius);
                (xf.pos - ext, xf.pos + ext)
            }
            ConvexShape::Capsule { half_height, radius } => {
                let axis = rot.z_axis.abs() * *half_height;
                let ext = axis + Vec3::splat(*radius);
                (xf.pos - ext, xf.pos + ext)
            }
            ConvexShape::Box { half_extents } => {
                let ext = rot.x_axis.abs() * half_extents.x
                    + rot.y_axis.abs() * half_extents.y
                    + rot.z_axis.abs() * half_extents.z;
                (xf.pos - ext, xf.pos + ext)
            }
            ConvexShape::ConvexHull(verts) => {
                if verts.is_empty() {
                    return (xf.pos, xf.pos);
                }
                let mut lo = Vec3::splat(f32::MAX);
                let mut hi = Vec3::splat(f32::MIN);
                for &v in verts {
                    let p = xf.transform_point(v);
                    lo = lo.min(p);
                    hi = hi.max(p);
                }
                (lo, hi)
            }
        }
    }

    /// Approximate diagonal local inertia tensor for a solid of given `mass`.
    pub fn inertia_diagonal(&self, mass: f32) -> Vec3 {
        let m = mass.max(1e-4);
        match self {
            ConvexShape::Sphere { radius } => Vec3::splat(0.4 * m * radius * radius),
            ConvexShape::Capsule { half_height, radius } => {
                let h = 2.0 * half_height;
                let r2 = radius * radius;
                let iz = 0.5 * m * r2;
                let ixy = m * (r2 * 0.25 + (h + 2.0 * radius).powi(2) / 12.0);
                Vec3::new(ixy, ixy, iz)
            }
            ConvexShape::Box { half_extents } => {
                let s = *half_extents * 2.0;
                m / 12.0
                    * Vec3::new(
                        s.y * s.y + s.z * s.z,
                        s.x * s.x + s.z * s.z,
                        s.x * s.x + s.y * s.y,
                    )
            }
            ConvexShape::ConvexHull(verts) => {
                if verts.is_empty() {
                    return Vec3::splat(m * 0.1);
                }
                let mut lo = Vec3::splat(f32::MAX);
                let mut hi = Vec3::splat(f32::MIN);
                for &v in verts {
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
                let s = (hi - lo).max(Vec3::splat(0.01));
                m / 12.0
                    * Vec3::new(
                        s.y * s.y + s.z * s.z,
                        s.x * s.x + s.z * s.z,
                        s.x * s.x + s.y * s.y,
                    )
            }
        }
        .max(Vec3::splat(1e-6))
    }
}

// ------------------------------------------------------------------ GJK + EPA

/// One Minkowski-difference support vertex `p = a - b`.
#[derive(Clone, Copy, Debug)]
pub struct SupportPoint {
    pub p: Vec3,
    pub a: Vec3,
    pub b: Vec3,
}

impl Default for SupportPoint {
    fn default() -> Self {
        Self { p: Vec3::ZERO, a: Vec3::ZERO, b: Vec3::ZERO }
    }
}

/// GJK simplex containing 1 to 4 vertices of the Minkowski difference.
#[derive(Clone, Copy, Debug, Default)]
pub struct Simplex {
    pub verts: [SupportPoint; 4],
    pub len: usize,
}

impl Simplex {
    #[inline]
    fn push_front(&mut self, s: SupportPoint) {
        let keep = self.len.min(3);
        for i in (0..keep).rev() {
            self.verts[i + 1] = self.verts[i];
        }
        self.verts[0] = s;
        self.len = (self.len + 1).min(4);
    }

    #[inline]
    fn contains_near(&self, p: Vec3, eps_sq: f32) -> bool {
        self.verts[..self.len].iter().any(|v| v.p.distance_squared(p) <= eps_sq)
    }
}

/// Exact penetration contact produced by GJK + EPA.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Contact {
    /// Unit contact normal pointing from B toward A (pushing A along `normal` separates A from B).
    pub normal: Vec3,
    /// Positive penetration depth.
    pub depth: f32,
    /// Contact witness point on shape A in world space.
    pub point_a: Vec3,
    /// Contact witness point on shape B in world space.
    pub point_b: Vec3,
}

const GJK_MAX_ITERS: usize = 32;
const EPA_MAX_ITERS: usize = 64;
const EPA_TOL: f32 = 1e-5;

#[inline]
fn minkowski_support(
    a: &ConvexShape,
    xa: &Transform,
    b: &ConvexShape,
    xb: &Transform,
    dir: Vec3,
) -> SupportPoint {
    let d = if dir.length_squared() > 1e-24 { dir } else { Vec3::X };
    let pa = a.support_world(xa, d);
    let pb = b.support_world(xb, -d);
    SupportPoint { p: pa - pb, a: pa, b: pb }
}

/// Deterministic unit vector perpendicular to `n`.
#[inline]
pub(crate) fn perpendicular_unit(n: Vec3) -> Vec3 {
    let axis = if n.x.abs() < 0.8 { Vec3::X } else { Vec3::Y };
    n.cross(axis).normalize_or(Vec3::Z)
}

/// Pure-Rust GJK intersection test (max 32 iterations).
/// Returns `Some(simplex)` when shapes A and B intersect or touch, `None` when separated.
pub fn gjk_intersect(
    a: &ConvexShape,
    xa: &Transform,
    b: &ConvexShape,
    xb: &Transform,
) -> Option<Simplex> {
    let mut dir = xa.pos - xb.pos;
    if dir.length_squared() < 1e-12 {
        dir = Vec3::X;
    }
    let mut simplex = Simplex::default();
    let first = minkowski_support(a, xa, b, xb, dir);
    simplex.push_front(first);
    dir = -first.p;
    if dir.length_squared() < 1e-12 {
        // Origin coincides with the first support point.
        return Some(simplex);
    }

    for _ in 0..GJK_MAX_ITERS {
        let s = minkowski_support(a, xa, b, xb, dir);
        if s.p.dot(dir) < -1e-7 {
            return None;
        }
        if simplex.contains_near(s.p, 1e-12) {
            // Support point did not advance beyond the existing simplex; check if origin is
            // contained on the simplex boundary or strictly outside.
            let proj = closest_point_on_simplex(&simplex);
            return if proj.length_squared() <= 1e-10 { Some(simplex) } else { None };
        }
        simplex.push_front(s);
        if evolve_simplex(&mut simplex, &mut dir) {
            return Some(simplex);
        }
        if dir.length_squared() < 1e-16 {
            return Some(simplex);
        }
    }
    None
}

/// Returns `true` when the simplex contains the origin; otherwise updates `simplex` and `dir`.
fn evolve_simplex(simplex: &mut Simplex, dir: &mut Vec3) -> bool {
    match simplex.len {
        2 => evolve_line(simplex, dir),
        3 => evolve_triangle(simplex, dir),
        4 => evolve_tetrahedron(simplex, dir),
        _ => false,
    }
}

fn evolve_line(simplex: &mut Simplex, dir: &mut Vec3) -> bool {
    let a = simplex.verts[0].p;
    let b = simplex.verts[1].p;
    let ab = b - a;
    let ao = -a;
    if ab.dot(ao) > 0.0 {
        let next_dir = ab.cross(ao).cross(ab);
        if next_dir.length_squared() < 1e-14 {
            // Origin lies directly on segment AB.
            *dir = perpendicular_unit(ab);
            return true;
        }
        *dir = next_dir;
    } else {
        simplex.len = 1;
        *dir = ao;
    }
    false
}

fn evolve_triangle(simplex: &mut Simplex, dir: &mut Vec3) -> bool {
    let a = simplex.verts[0];
    let b = simplex.verts[1];
    let c = simplex.verts[2];
    let ab = b.p - a.p;
    let ac = c.p - a.p;
    let ao = -a.p;
    let abc = ab.cross(ac);

    if abc.cross(ac).dot(ao) > 0.0 {
        if ac.dot(ao) > 0.0 {
            simplex.verts[1] = c;
            simplex.len = 2;
            let d = ac.cross(ao).cross(ac);
            if d.length_squared() < 1e-14 {
                return true;
            }
            *dir = d;
        } else {
            simplex.len = 2;
            return evolve_line(simplex, dir);
        }
    } else if ab.cross(abc).dot(ao) > 0.0 {
        simplex.len = 2;
        return evolve_line(simplex, dir);
    } else {
        let side = abc.dot(ao);
        if side.abs() < 1e-10 {
            // Origin lies directly on triangle ABC.
            return true;
        }
        if side > 0.0 {
            *dir = abc;
        } else {
            simplex.verts[1] = c;
            simplex.verts[2] = b;
            *dir = -abc;
        }
    }
    false
}

fn evolve_tetrahedron(simplex: &mut Simplex, dir: &mut Vec3) -> bool {
    let a = simplex.verts[0];
    let mut b = simplex.verts[1];
    let mut c = simplex.verts[2];
    let d = simplex.verts[3];

    let mut ab = b.p - a.p;
    let mut ac = c.p - a.p;
    let ad = d.p - a.p;
    let ao = -a.p;

    let vol6 = ab.cross(ac).dot(ad);
    if vol6.abs() < 1e-12 {
        // Coplanar 4th vertex: reduce to triangle ABC and check if origin is contained.
        simplex.len = 3;
        return evolve_triangle(simplex, dir);
    }
    // Enforce outward orientation: (B-A)x(C-A) points away from D (dot(D-A) < 0).
    if vol6 > 0.0 {
        std::mem::swap(&mut b, &mut c);
        simplex.verts[1] = b;
        simplex.verts[2] = c;
        ab = b.p - a.p;
        ac = c.p - a.p;
    }

    let abc = ab.cross(ac);
    let acd = ac.cross(ad);
    let adb = ad.cross(ab);

    if abc.dot(ao) > 0.0 {
        simplex.len = 3;
        return evolve_triangle(simplex, dir);
    }
    if acd.dot(ao) > 0.0 {
        simplex.verts[1] = c;
        simplex.verts[2] = d;
        simplex.len = 3;
        return evolve_triangle(simplex, dir);
    }
    if adb.dot(ao) > 0.0 {
        simplex.verts[1] = d;
        simplex.verts[2] = b;
        simplex.len = 3;
        return evolve_triangle(simplex, dir);
    }
    true
}

fn closest_point_on_simplex(s: &Simplex) -> Vec3 {
    match s.len {
        0 => Vec3::splat(f32::MAX),
        1 => s.verts[0].p,
        2 => {
            let a = s.verts[0].p;
            let ab = s.verts[1].p - a;
            let t = (-a.dot(ab) / ab.length_squared().max(1e-18)).clamp(0.0, 1.0);
            a + ab * t
        }
        3 => {
            let (u, v, w) =
                barycentric_closest_to_origin(s.verts[0].p, s.verts[1].p, s.verts[2].p);
            s.verts[0].p * u + s.verts[1].p * v + s.verts[2].p * w
        }
        _ => Vec3::ZERO,
    }
}

/// Closest point on triangle `(a, b, c)` to the origin as barycentric coordinates `(u, v, w)`.
fn barycentric_closest_to_origin(a: Vec3, b: Vec3, c: Vec3) -> (f32, f32, f32) {
    let ab = b - a;
    let ac = c - a;
    let ap = -a;
    let d1 = ab.dot(ap);
    let d2 = ac.dot(ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return (1.0, 0.0, 0.0);
    }
    let bp = -b;
    let d3 = ab.dot(bp);
    let d4 = ac.dot(bp);
    if d3 >= 0.0 && d4 <= d3 {
        return (0.0, 1.0, 0.0);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3).max(1e-12);
        return (1.0 - v, v, 0.0);
    }
    let cp = -c;
    let d5 = ab.dot(cp);
    let d6 = ac.dot(cp);
    if d6 >= 0.0 && d5 <= d6 {
        return (0.0, 0.0, 1.0);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6).max(1e-12);
        return (1.0 - w, 0.0, w);
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6)).max(1e-12);
        return (0.0, 1.0 - w, w);
    }
    let denom = 1.0 / (va + vb + vc).max(1e-12);
    let v = vb * denom;
    let w = vc * denom;
    (1.0 - v - w, v, w)
}

#[derive(Clone, Copy, Debug)]
struct EpaFace {
    idx: [usize; 3],
    normal: Vec3,
    dist: f32,
}

fn make_epa_face(verts: &[SupportPoint], i0: usize, i1: usize, i2: usize, interior: Vec3) -> Option<EpaFace> {
    let a = verts[i0].p;
    let b = verts[i1].p;
    let c = verts[i2].p;
    let raw = (b - a).cross(c - a);
    let len = raw.length();
    if len < 1e-9 || !len.is_finite() {
        return None;
    }
    let mut normal = raw / len;
    let mut idx = [i0, i1, i2];
    if normal.dot(a - interior) < 0.0 {
        normal = -normal;
        idx.swap(1, 2);
    }
    let dist = normal.dot(a);
    Some(EpaFace { idx, normal, dist })
}

/// Build an initial closed convex polytope enclosing the origin from any 1..=4 GJK simplex.
fn init_epa_polytope(
    a: &ConvexShape,
    xa: &Transform,
    b: &ConvexShape,
    xb: &Transform,
    simplex: &Simplex,
) -> Option<(Vec<SupportPoint>, Vec<EpaFace>, Vec3)> {
    let mut verts: Vec<SupportPoint> = Vec::with_capacity(64);
    let mut faces: Vec<EpaFace> = Vec::with_capacity(96);

    match simplex.len {
        4 => {
            verts.extend_from_slice(&simplex.verts);
            let interior = (verts[0].p + verts[1].p + verts[2].p + verts[3].p) * 0.25;
            for &(i0, i1, i2) in &[(0, 1, 2), (0, 2, 3), (0, 3, 1), (1, 3, 2)] {
                if let Some(f) = make_epa_face(&verts, i0, i1, i2, interior) {
                    faces.push(f);
                }
            }
            if faces.len() == 4 {
                return Some((verts, faces, interior));
            }
            // Fall through to blowup if tetrahedron was degenerate.
            verts.clear();
            faces.clear();
        }
        3 => {
            let v0 = simplex.verts[0];
            let v1 = simplex.verts[1];
            let v2 = simplex.verts[2];
            let n = (v1.p - v0.p).cross(v2.p - v0.p).normalize_or(Vec3::Z);
            let d0 = minkowski_support(a, xa, b, xb, n);
            let d1 = minkowski_support(a, xa, b, xb, -n);
            verts.extend_from_slice(&[v0, v1, v2, d0, d1]);
            let interior = (v0.p + v1.p + v2.p + d0.p + d1.p) * 0.2;
            let tri_list = [
                (3, 0, 1),
                (3, 1, 2),
                (3, 2, 0),
                (4, 1, 0),
                (4, 2, 1),
                (4, 0, 2),
            ];
            for &(i0, i1, i2) in &tri_list {
                if let Some(f) = make_epa_face(&verts, i0, i1, i2, interior) {
                    faces.push(f);
                }
            }
            if faces.len() >= 4 {
                return Some((verts, faces, interior));
            }
            verts.clear();
            faces.clear();
        }
        2 => {
            let v0 = simplex.verts[0];
            let v1 = simplex.verts[1];
            let axis = (v1.p - v0.p).normalize_or(Vec3::X);
            let u = perpendicular_unit(axis);
            let v = axis.cross(u);
            let c0 = minkowski_support(a, xa, b, xb, u);
            let c1 = minkowski_support(a, xa, b, xb, -0.5 * u + 0.866_025_4 * v);
            let c2 = minkowski_support(a, xa, b, xb, -0.5 * u - 0.866_025_4 * v);
            verts.extend_from_slice(&[v0, v1, c0, c1, c2]);
            let interior = (v0.p + v1.p + c0.p + c1.p + c2.p) * 0.2;
            let tri_list = [
                (0, 2, 3),
                (0, 3, 4),
                (0, 4, 2),
                (1, 3, 2),
                (1, 4, 3),
                (1, 2, 4),
            ];
            for &(i0, i1, i2) in &tri_list {
                if let Some(f) = make_epa_face(&verts, i0, i1, i2, interior) {
                    faces.push(f);
                }
            }
            if faces.len() >= 4 {
                return Some((verts, faces, interior));
            }
            verts.clear();
            faces.clear();
        }
        _ => {}
    }

    // General fallback: 6 cardinal axes forming an octahedron around the origin.
    let dirs = [Vec3::X, -Vec3::X, Vec3::Y, -Vec3::Y, Vec3::Z, -Vec3::Z];
    for d in dirs {
        verts.push(minkowski_support(a, xa, b, xb, d));
    }
    let interior = verts.iter().map(|v| v.p).sum::<Vec3>() / 6.0;
    let oct_faces = [
        (0, 2, 4),
        (2, 1, 4),
        (1, 3, 4),
        (3, 0, 4),
        (2, 0, 5),
        (1, 2, 5),
        (3, 1, 5),
        (0, 3, 5),
    ];
    for &(i0, i1, i2) in &oct_faces {
        if let Some(f) = make_epa_face(&verts, i0, i1, i2, interior) {
            faces.push(f);
        }
    }
    if faces.len() >= 4 { Some((verts, faces, interior)) } else { None }
}

/// Run GJK + EPA collision detection on two arbitrary convex shapes with transforms.
///
/// Returns `Some(Contact)` with exact penetration depth, unit normal (pointing from B toward A),
/// and world-space witness points on A and B, or `None` if separated.
pub fn gjk_epa(
    a: &ConvexShape,
    xa: &Transform,
    b: &ConvexShape,
    xb: &Transform,
) -> Option<Contact> {
    let simplex = gjk_intersect(a, xa, b, xb)?;

    let Some((mut verts, mut faces, interior)) = init_epa_polytope(a, xa, b, xb, &simplex) else {
        // Degenerate zero-volume intersection (e.g. grazing point touch).
        let n = (xa.pos - xb.pos).normalize_or(Vec3::Z);
        let pa = a.support_world(xa, -n);
        let pb = b.support_world(xb, n);
        let depth = (pb - pa).dot(n).max(0.0);
        return Some(Contact { normal: n, depth, point_a: pa, point_b: pb });
    };

    let mut horizon: Vec<(usize, usize)> = Vec::with_capacity(32);

    for _ in 0..EPA_MAX_ITERS {
        let mut best_idx = 0usize;
        let mut best_dist = f32::INFINITY;
        for (i, f) in faces.iter().enumerate() {
            if f.dist < best_dist {
                best_dist = f.dist;
                best_idx = i;
            }
        }
        if !best_dist.is_finite() {
            return None;
        }
        let best = faces[best_idx];
        let s = minkowski_support(a, xa, b, xb, best.normal);
        let s_dist = s.p.dot(best.normal);

        if s_dist - best.dist < EPA_TOL || verts.len() >= 128 {
            return Some(contact_from_face(&verts, best));
        }

        // Expand polytope: remove faces visible from `s.p` and stitch horizon boundary.
        horizon.clear();
        let new_idx = verts.len();
        verts.push(s);

        let mut i = 0;
        while i < faces.len() {
            let f = faces[i];
            let visible = i == best_idx || f.normal.dot(s.p - verts[f.idx[0]].p) > 1e-6;
            if visible {
                let edges = [
                    (f.idx[0], f.idx[1]),
                    (f.idx[1], f.idx[2]),
                    (f.idx[2], f.idx[0]),
                ];
                for (e0, e1) in edges {
                    if let Some(pos) = horizon.iter().position(|&(h0, h1)| h0 == e1 && h1 == e0) {
                        horizon.swap_remove(pos);
                    } else {
                        horizon.push((e0, e1));
                    }
                }
                faces.swap_remove(i);
                // Note: if `best_idx` was the last element, swapping invalidates its index;
                // once removed we set `best_idx = usize::MAX` to avoid re-triggering.
                if i == best_idx {
                    best_idx = usize::MAX;
                } else if best_idx == faces.len() {
                    best_idx = i;
                }
            } else {
                i += 1;
            }
        }

        if horizon.is_empty() {
            return Some(contact_from_face(&verts, best));
        }

        let mut added_any = false;
        for &(e0, e1) in &horizon {
            if let Some(nf) = make_epa_face(&verts, e0, e1, new_idx, interior) {
                faces.push(nf);
                added_any = true;
            }
        }
        if !added_any || faces.is_empty() {
            return Some(contact_from_face(&verts, best));
        }
    }

    faces
        .iter()
        .copied()
        .min_by(|a, b| a.dist.total_cmp(&b.dist))
        .map(|best| contact_from_face(&verts, best))
}

fn contact_from_face(verts: &[SupportPoint], face: EpaFace) -> Contact {
    let v0 = verts[face.idx[0]];
    let v1 = verts[face.idx[1]];
    let v2 = verts[face.idx[2]];
    let (u, v, w) = barycentric_closest_to_origin(v0.p, v1.p, v2.p);
    let point_a = v0.a * u + v1.a * v + v2.a * w;
    let point_b = v0.b * u + v1.b * v + v2.b * w;
    let normal = (-face.normal).normalize_or(Vec3::Z);
    let depth = face.dist.max(0.0);
    Contact { normal, depth, point_a, point_b }
}

// ------------------------------------------------------------------ box face manifold clipping

/// Generate a multi-point contact manifold for two overlapping oriented boxes using the
/// GJK/EPA contact normal and Sutherland-Hodgman face clipping.
///
/// For face-face contacts this yields up to 4 stable support points (rock-solid box stacking).
/// For edge-edge contacts (where no face aligns closely with the EPA normal) it preserves the
/// exact GJK/EPA contact.
#[allow(clippy::too_many_arguments)]
pub fn box_face_manifold(
    pos_a: Vec3,
    rot_a: Mat3,
    half_a: Vec3,
    pos_b: Vec3,
    rot_b: Mat3,
    half_b: Vec3,
    epa: &Contact,
    out: &mut Vec<Contact>,
) {
    let n = epa.normal; // B -> A
    // Best face of A pointing toward B (along -n) and best face of B pointing toward A (along +n).
    let (ax_a, dot_a) = most_aligned_axis(rot_a, -n);
    let (ax_b, dot_b) = most_aligned_axis(rot_b, n);

    // If neither box has a face reasonably aligned with the normal, this is an edge-edge contact.
    if dot_a.abs() < 0.72 && dot_b.abs() < 0.72 {
        out.push(*epa);
        return;
    }

    // Reference face = the face most aligned with the separation normal.
    let a_is_ref = dot_a.abs() >= dot_b.abs();
    let (ref_pos, ref_rot, ref_half, ref_ax, ref_sign, inc_pos, inc_rot, inc_half, inc_ax, inc_sign) =
        if a_is_ref {
            (
                pos_a,
                rot_a,
                half_a,
                ax_a,
                if dot_a >= 0.0 { 1.0 } else { -1.0 },
                pos_b,
                rot_b,
                half_b,
                ax_b,
                if dot_b >= 0.0 { 1.0 } else { -1.0 },
            )
        } else {
            (
                pos_b,
                rot_b,
                half_b,
                ax_b,
                if dot_b >= 0.0 { 1.0 } else { -1.0 },
                pos_a,
                rot_a,
                half_a,
                ax_a,
                if dot_a >= 0.0 { 1.0 } else { -1.0 },
            )
        };

    // Build incident quad (4 vertices in world space).
    let inc_u = (inc_ax + 1) % 3;
    let inc_v = (inc_ax + 2) % 3;
    let inc_center = inc_pos + axis_col(inc_rot, inc_ax) * (inc_sign * inc_half[inc_ax]);
    let eu = axis_col(inc_rot, inc_u) * inc_half[inc_u];
    let ev = axis_col(inc_rot, inc_v) * inc_half[inc_v];
    let mut poly = [Vec3::ZERO; 16];
    let mut poly_len = 4usize;
    poly[0] = inc_center - eu - ev;
    poly[1] = inc_center + eu - ev;
    poly[2] = inc_center + eu + ev;
    poly[3] = inc_center - eu + ev;

    // Clip incident quad against the 4 side planes of the reference face.
    let ref_u = (ref_ax + 1) % 3;
    let ref_v = (ref_ax + 2) % 3;
    let ru_dir = axis_col(ref_rot, ref_u);
    let rv_dir = axis_col(ref_rot, ref_v);
    let ref_normal = axis_col(ref_rot, ref_ax) * ref_sign;
    let ref_face_center = ref_pos + ref_normal * ref_half[ref_ax];

    let side_planes = [
        (ru_dir, ref_pos.dot(ru_dir) + ref_half[ref_u]),
        (-ru_dir, ref_pos.dot(-ru_dir) + ref_half[ref_u]),
        (rv_dir, ref_pos.dot(rv_dir) + ref_half[ref_v]),
        (-rv_dir, ref_pos.dot(-rv_dir) + ref_half[ref_v]),
    ];

    let mut scratch = [Vec3::ZERO; 16];
    for (plane_n, plane_d) in side_planes {
        poly_len = clip_polygon_plane(&poly[..poly_len], plane_n, plane_d, &mut scratch);
        if poly_len == 0 {
            out.push(*epa);
            return;
        }
        poly[..poly_len].copy_from_slice(&scratch[..poly_len]);
    }

    // Keep points behind (or on) the reference face plane.
    let mut candidates: [(Vec3, f32); 16] = [(Vec3::ZERO, 0.0); 16];
    let mut cand_len = 0usize;
    for &p in &poly[..poly_len] {
        let sep = (p - ref_face_center).dot(ref_normal);
        if sep <= 1e-4 {
            candidates[cand_len] = (p, (-sep).max(0.0));
            cand_len += 1;
        }
    }

    if cand_len == 0 {
        out.push(*epa);
        return;
    }

    // If more than 4 clipped points, pick up to 4 well-spread points (deepest + extremal).
    let emit = |p: Vec3, depth: f32, out: &mut Vec<Contact>| {
        let (point_a, point_b) = if a_is_ref {
            (p - n * depth, p)
        } else {
            (p, p + n * depth)
        };
        out.push(Contact { normal: n, depth: depth.max(1e-5), point_a, point_b });
    };

    if cand_len <= 4 {
        for &(p, d) in &candidates[..cand_len] {
            emit(p, d, out);
        }
    } else {
        // Select deepest point, then farthest from it, then max triangle area, then max quad span.
        let mut sel = [0usize; 4];
        sel[0] = (0..cand_len)
            .max_by(|&i, &j| candidates[i].1.total_cmp(&candidates[j].1))
            .unwrap();
        sel[1] = (0..cand_len)
            .max_by(|&i, &j| {
                candidates[i]
                    .0
                    .distance_squared(candidates[sel[0]].0)
                    .total_cmp(&candidates[j].0.distance_squared(candidates[sel[0]].0))
            })
            .unwrap();
        let p0 = candidates[sel[0]].0;
        let p1 = candidates[sel[1]].0;
        sel[2] = (0..cand_len)
            .max_by(|&i, &j| {
                let ai = (candidates[i].0 - p0).cross(p1 - p0).length_squared();
                let aj = (candidates[j].0 - p0).cross(p1 - p0).length_squared();
                ai.total_cmp(&aj)
            })
            .unwrap();
        let p2 = candidates[sel[2]].0;
        let tri_n = (p1 - p0).cross(p2 - p0);
        sel[3] = (0..cand_len)
            .max_by(|&i, &j| {
                let si = -(candidates[i].0 - p0).cross(p1 - p0).dot(tri_n);
                let sj = -(candidates[j].0 - p0).cross(p1 - p0).dot(tri_n);
                si.total_cmp(&sj)
            })
            .unwrap();
        for k in 0..4 {
            let idx = sel[k];
            if !sel[..k].contains(&idx) {
                emit(candidates[idx].0, candidates[idx].1, out);
            }
        }
    }
}

#[inline]
fn axis_col(rot: Mat3, idx: usize) -> Vec3 {
    match idx {
        0 => rot.x_axis,
        1 => rot.y_axis,
        _ => rot.z_axis,
    }
}

#[inline]
fn most_aligned_axis(rot: Mat3, dir: Vec3) -> (usize, f32) {
    let d0 = rot.x_axis.dot(dir);
    let d1 = rot.y_axis.dot(dir);
    let d2 = rot.z_axis.dot(dir);
    if d0.abs() >= d1.abs() && d0.abs() >= d2.abs() {
        (0, d0)
    } else if d1.abs() >= d2.abs() {
        (1, d1)
    } else {
        (2, d2)
    }
}

/// Clip polygon against half-space `p.dot(plane_n) <= plane_d`.
fn clip_polygon_plane(poly: &[Vec3], plane_n: Vec3, plane_d: f32, out: &mut [Vec3; 16]) -> usize {
    let n = poly.len();
    if n == 0 {
        return 0;
    }
    let mut count = 0usize;
    let mut prev = poly[n - 1];
    let mut prev_d = prev.dot(plane_n) - plane_d;
    for &cur in poly {
        let cur_d = cur.dot(plane_n) - plane_d;
        let prev_in = prev_d <= 1e-5;
        let cur_in = cur_d <= 1e-5;
        if prev_in != cur_in && count < 16 {
            let t = (prev_d / (prev_d - cur_d)).clamp(0.0, 1.0);
            out[count] = prev.lerp(cur, t);
            count += 1;
        }
        if cur_in && count < 16 {
            out[count] = cur;
            count += 1;
        }
        prev = cur;
        prev_d = cur_d;
    }
    count
}

// ------------------------------------------------------------------ Particle XPBD constraints

/// XPBD stretch / distance constraint between particles `a` and `b`.
#[derive(Clone, Copy, Debug)]
pub struct DistanceConstraint {
    pub a: usize,
    pub b: usize,
    pub rest_len: f32,
    pub compliance: f32,
}

/// Solve a single XPBD distance constraint in-place with Lagrange multiplier accumulation.
#[allow(clippy::too_many_arguments)]
#[inline]
pub fn solve_distance_xpbd(
    pa: &mut Vec3,
    pb: &mut Vec3,
    wa: f32,
    wb: f32,
    rest_len: f32,
    compliance: f32,
    dt: f32,
    lambda: &mut f32,
) {
    let w_sum = wa + wb;
    if w_sum <= 1e-12 {
        return;
    }
    let d = *pb - *pa;
    let len2 = d.length_squared();
    if len2 < 1e-18 {
        return;
    }
    let len = len2.sqrt();
    let n = d / len;
    let c = len - rest_len;
    let alpha_tilde = compliance / (dt * dt).max(1e-12);
    let d_lambda = (-c - alpha_tilde * *lambda) / (w_sum + alpha_tilde);
    *lambda += d_lambda;
    let corr = n * d_lambda;
    *pa -= corr * wa;
    *pb += corr * wb;
}

/// XPBD dihedral bending constraint for two triangles `(p0, p1, p2)` and `(p1, p0, p3)`
/// sharing hinge edge `(p0, p1)`.
#[derive(Clone, Copy, Debug)]
pub struct BendingConstraint {
    pub p0: usize,
    pub p1: usize,
    pub p2: usize,
    pub p3: usize,
    pub rest_angle: f32,
    pub compliance: f32,
}

/// Compute signed dihedral angle between triangles `(p0, p1, p2)` and `(p1, p0, p3)`.
/// Returns `0.0` when the two triangles are flat/coplanar with aligned normals.
#[inline]
pub fn dihedral_angle(p0: Vec3, p1: Vec3, p2: Vec3, p3: Vec3) -> Option<f32> {
    let e = p1 - p0;
    let e_len = e.length();
    if e_len < 1e-8 {
        return None;
    }
    let n1 = e.cross(p2 - p0);
    let n2 = (p3 - p0).cross(e);
    let a1 = n1.length();
    let a2 = n2.length();
    if a1 < 1e-8 || a2 < 1e-8 {
        return None;
    }
    let n1_hat = n1 / a1;
    let n2_hat = n2 / a2;
    let sin_a = n1_hat.cross(n2_hat).dot(e / e_len);
    let cos_a = n1_hat.dot(n2_hat).clamp(-1.0, 1.0);
    Some(sin_a.atan2(cos_a))
}

/// Solve an XPBD isometric/dihedral bending constraint with exact non-singular cotangent gradients.
///
/// Conserves both linear and angular momentum and has zero `arccos` singularity on flat cloth.
#[allow(clippy::too_many_arguments)]
#[inline]
pub fn solve_bending_xpbd(
    p0: &mut Vec3,
    p1: &mut Vec3,
    p2: &mut Vec3,
    p3: &mut Vec3,
    w: [f32; 4],
    rest_angle: f32,
    compliance: f32,
    dt: f32,
    lambda: &mut f32,
) {
    let e = *p1 - *p0;
    let e_len = e.length();
    if e_len < 1e-7 {
        return;
    }
    let r2 = *p2 - *p0;
    let r3 = *p3 - *p0;
    let n1 = e.cross(r2);
    let n2 = r3.cross(e);
    let a1 = n1.length();
    let a2 = n2.length();
    if a1 < 1e-7 || a2 < 1e-7 {
        return;
    }
    let n1_hat = n1 / a1;
    let n2_hat = n2 / a2;
    let e_hat = e / e_len;
    let sin_a = n1_hat.cross(n2_hat).dot(e_hat);
    let cos_a = n1_hat.dot(n2_hat).clamp(-1.0, 1.0);
    let phi = sin_a.atan2(cos_a);
    let mut c = phi - rest_angle;
    if c > std::f32::consts::PI {
        c -= std::f32::consts::TAU;
    } else if c < -std::f32::consts::PI {
        c += std::f32::consts::TAU;
    }

    // Exact gradients of signed dihedral angle phi w.r.t. (p0, p1, p2, p3).
    let g2 = -(e_len / a1) * n1_hat;
    let g3 = -(e_len / a2) * n2_hat;
    let g1 = (r2.dot(e) / (e_len * a1)) * n1_hat + (r3.dot(e) / (e_len * a2)) * n2_hat;
    let g0 = -(g1 + g2 + g3);

    let denom = w[0] * g0.length_squared()
        + w[1] * g1.length_squared()
        + w[2] * g2.length_squared()
        + w[3] * g3.length_squared();
    if denom < 1e-12 {
        return;
    }
    let alpha_tilde = compliance / (dt * dt).max(1e-12);
    let d_lambda = (-c - alpha_tilde * *lambda) / (denom + alpha_tilde);
    *lambda += d_lambda;

    *p0 += g0 * (w[0] * d_lambda);
    *p1 += g1 * (w[1] * d_lambda);
    *p2 += g2 * (w[2] * d_lambda);
    *p3 += g3 * (w[3] * d_lambda);
}

/// XPBD tetrahedral signed-volume constraint.
#[derive(Clone, Copy, Debug)]
pub struct TetVolumeConstraint {
    pub idx: [usize; 4],
    pub rest_vol: f32,
    pub compliance: f32,
}

/// Signed volume of tetrahedron `(p0, p1, p2, p3)`.
#[inline]
pub fn tet_signed_volume(p0: Vec3, p1: Vec3, p2: Vec3, p3: Vec3) -> f32 {
    (p1 - p0).cross(p2 - p0).dot(p3 - p0) / 6.0
}

/// Solve one XPBD tetrahedral volume constraint.
pub fn solve_tet_volume_xpbd(
    x: &mut [Vec3],
    inv_mass: &[f32],
    c: &TetVolumeConstraint,
    dt: f32,
    lambda: &mut f32,
) {
    let [i0, i1, i2, i3] = c.idx;
    let (p0, p1, p2, p3) = (x[i0], x[i1], x[i2], x[i3]);
    let g3 = (p1 - p0).cross(p2 - p0) / 6.0;
    let g2 = (p3 - p0).cross(p1 - p0) / 6.0;
    let g1 = (p2 - p0).cross(p3 - p0) / 6.0;
    let g0 = -(g1 + g2 + g3);
    let vol = (p1 - p0).cross(p2 - p0).dot(p3 - p0) / 6.0;
    let err = vol - c.rest_vol;

    let denom = inv_mass[i0] * g0.length_squared()
        + inv_mass[i1] * g1.length_squared()
        + inv_mass[i2] * g2.length_squared()
        + inv_mass[i3] * g3.length_squared();
    if denom < 1e-14 {
        return;
    }
    let alpha_tilde = c.compliance / (dt * dt).max(1e-12);
    let d_lambda = (-err - alpha_tilde * *lambda) / (denom + alpha_tilde);
    *lambda += d_lambda;

    x[i0] += g0 * (inv_mass[i0] * d_lambda);
    x[i1] += g1 * (inv_mass[i1] * d_lambda);
    x[i2] += g2 * (inv_mass[i2] * d_lambda);
    x[i3] += g3 * (inv_mass[i3] * d_lambda);
}

/// Signed enclosed volume of a closed triangulated surface mesh.
pub fn mesh_signed_volume(x: &[Vec3], tris: &[[u32; 3]]) -> f32 {
    if x.is_empty() || tris.is_empty() {
        return 0.0;
    }
    let cm = x.iter().copied().sum::<Vec3>() / x.len() as f32;
    let mut sum = 0.0f32;
    for &[a, b, c] in tris {
        let pa = x[a as usize] - cm;
        let pb = x[b as usize] - cm;
        let pc = x[c as usize] - cm;
        sum += pa.cross(pb).dot(pc);
    }
    sum / 6.0
}

/// Solve an XPBD global closed-mesh volume constraint (`C = V(x) - rest_vol`).
///
/// Prevents softbody surface meshes from flattening or inverting on impact while
/// producing natural volume-preserving bulge.
#[allow(clippy::too_many_arguments)]
pub fn solve_mesh_volume_xpbd(
    x: &mut [Vec3],
    inv_mass: &[f32],
    tris: &[[u32; 3]],
    rest_vol: f32,
    compliance: f32,
    dt: f32,
    lambda: &mut f32,
    grad_buf: &mut Vec<Vec3>,
) {
    let n = x.len();
    if n == 0 || tris.is_empty() {
        return;
    }
    grad_buf.clear();
    grad_buf.resize(n, Vec3::ZERO);

    let cm = x.iter().copied().sum::<Vec3>() / n as f32;
    let mut vol6 = 0.0f32;
    for &[ia, ib, ic] in tris {
        let (a, b, c) = (ia as usize, ib as usize, ic as usize);
        let pa = x[a] - cm;
        let pb = x[b] - cm;
        let pc = x[c] - cm;
        let ab = pa.cross(pb);
        vol6 += ab.dot(pc);
        grad_buf[a] += pb.cross(pc) / 6.0;
        grad_buf[b] += pc.cross(pa) / 6.0;
        grad_buf[c] += ab / 6.0;
    }
    let vol = vol6 / 6.0;
    let err = vol - rest_vol;

    let mut denom = 0.0f32;
    for i in 0..n {
        denom += inv_mass[i] * grad_buf[i].length_squared();
    }
    if denom < 1e-12 {
        return;
    }
    let alpha_tilde = compliance / (dt * dt).max(1e-12);
    let d_lambda = (-err - alpha_tilde * *lambda) / (denom + alpha_tilde);
    *lambda += d_lambda;

    for i in 0..n {
        let w = inv_mass[i];
        if w > 0.0 {
            x[i] += grad_buf[i] * (w * d_lambda);
        }
    }
}

/// Extract closest rotation quaternion from covariance matrix `a` (Müller 2016 iterative polar decomposition).
pub fn extract_rotation(a: Mat3, start: Quat) -> Quat {
    let mut q = start.normalize();
    for _ in 0..12 {
        let r = Mat3::from_quat(q);
        let omega =
            r.x_axis.cross(a.x_axis) + r.y_axis.cross(a.y_axis) + r.z_axis.cross(a.z_axis);
        let denom = (r.x_axis.dot(a.x_axis) + r.y_axis.dot(a.y_axis) + r.z_axis.dot(a.z_axis))
            .abs()
            + 1e-9;
        let omega = omega / denom;
        let w2 = omega.length_squared();
        if w2 < 1e-18 {
            break;
        }
        let w = w2.sqrt();
        q = (Quat::from_axis_angle(omega / w, w) * q).normalize();
    }
    q
}

/// Solve an XPBD compliant shape-matching constraint toward the best rigid fit of `rest_q`.
pub fn solve_shape_matching_xpbd(
    x: &mut [Vec3],
    inv_mass: &[f32],
    rest_q: &[Vec3],
    rot: &mut Quat,
    compliance: f32,
    dt: f32,
    lambdas: &mut [Vec3],
) {
    let n = x.len();
    if n == 0 || rest_q.len() != n {
        return;
    }
    let mut cm = Vec3::ZERO;
    let mut mass_sum = 0.0f32;
    for (i, &p) in x.iter().enumerate() {
        let m = if inv_mass[i] > 1e-9 { 1.0 / inv_mass[i] } else { 1.0 };
        cm += p * m;
        mass_sum += m;
    }
    cm /= mass_sum.max(1e-9);

    let mut a = Mat3::ZERO;
    for (i, (&p, &q)) in x.iter().zip(rest_q).enumerate() {
        let m = if inv_mass[i] > 1e-9 { 1.0 / inv_mass[i] } else { 1.0 };
        let r = (p - cm) * m;
        a.x_axis += r * q.x;
        a.y_axis += r * q.y;
        a.z_axis += r * q.z;
    }
    *rot = extract_rotation(a, *rot);
    let r_mat = Mat3::from_quat(*rot);

    let alpha_tilde = compliance / (dt * dt).max(1e-12);
    for i in 0..n {
        let w = inv_mass[i];
        if w <= 0.0 {
            continue;
        }
        let goal = cm + r_mat * rest_q[i];
        let err = x[i] - goal;
        let d_lambda = (-err - lambdas[i] * alpha_tilde) / (w + alpha_tilde);
        lambdas[i] += d_lambda;
        x[i] += d_lambda * w;
    }
}

// ------------------------------------------------------------------ Spatial Hash (cloth self-collision)

/// Deterministic spatial hash for O(N) particle self-collision queries.
#[derive(Default)]
pub struct SpatialHash {
    entries: Vec<((i32, i32, i32), usize)>,
}

impl SpatialHash {
    /// Resolve particle-particle self-collision for pairs not in `excluded_pairs`
    /// (which must be sorted ascending `(min, max)`).
    pub fn solve_self_collisions(
        &mut self,
        x: &mut [Vec3],
        inv_mass: &[f32],
        thickness: f32,
        excluded_pairs: &[(usize, usize)],
    ) {
        let n = x.len();
        if n < 2 || thickness <= 1e-6 {
            return;
        }
        let inv_h = 1.0 / thickness;
        self.entries.clear();
        self.entries.reserve(n);
        for (i, &p) in x.iter().enumerate() {
            if p.is_finite() {
                let key = (
                    (p.x * inv_h).floor() as i32,
                    (p.y * inv_h).floor() as i32,
                    (p.z * inv_h).floor() as i32,
                );
                self.entries.push((key, i));
            }
        }
        self.entries.sort_unstable();
        let t2 = thickness * thickness;

        for idx in 0..self.entries.len() {
            let ((cx, cy, cz), i) = self.entries[idx];
            let wi = inv_mass[i];
            for dx in -1..=1 {
                for dy in -1..=1 {
                    for dz in -1..=1 {
                        let nkey = (cx + dx, cy + dy, cz + dz);
                        let start = self.entries.partition_point(|&(k, _)| k < nkey);
                        for &(k, j) in &self.entries[start..] {
                            if k != nkey {
                                break;
                            }
                            if j <= i {
                                continue;
                            }
                            let wj = inv_mass[j];
                            let w_sum = wi + wj;
                            if w_sum <= 1e-12 {
                                continue;
                            }
                            if excluded_pairs.binary_search(&(i, j)).is_ok() {
                                continue;
                            }
                            let d = x[j] - x[i];
                            let d2 = d.length_squared();
                            if d2 < t2 && d2 > 1e-16 {
                                let dist = d2.sqrt();
                                let corr = d * ((thickness - dist) / (dist * w_sum));
                                x[i] -= corr * wi;
                                x[j] += corr * wj;
                            }
                        }
                    }
                }
            }
        }
    }
}

// ------------------------------------------------------------------ Rigid-Body XPBD (Müller 2020)

/// Rigid body state for unified substepped XPBD simulation.
#[derive(Clone, Debug)]
pub struct RigidBodyState {
    pub pos: Vec3,
    pub prev_pos: Vec3,
    pub quat: Quat,
    pub prev_quat: Quat,
    pub vel: Vec3,
    pub angvel: Vec3,
    pub inv_mass: f32,
    pub inv_inertia_local: Vec3,
    pub shape: ConvexShape,
    pub restitution: f32,
    pub friction: f32,
}

impl RigidBodyState {
    /// Create a dynamic or static (`mass <= 0.0`) rigid body.
    pub fn new(pos: Vec3, quat: Quat, mass: f32, shape: ConvexShape) -> Self {
        let q = quat.normalize();
        let (inv_mass, inv_inertia_local) = if mass > 0.0 {
            let inertia = shape.inertia_diagonal(mass);
            (1.0 / mass, Vec3::ONE / inertia)
        } else {
            (0.0, Vec3::ZERO)
        };
        Self {
            pos,
            prev_pos: pos,
            quat: q,
            prev_quat: q,
            vel: Vec3::ZERO,
            angvel: Vec3::ZERO,
            inv_mass,
            inv_inertia_local,
            shape,
            restitution: 0.2,
            friction: 0.5,
        }
    }

    #[inline]
    pub fn is_dynamic(&self) -> bool {
        self.inv_mass > 0.0
    }

    #[inline]
    pub fn transform(&self) -> Transform {
        Transform { pos: self.pos, rot: self.quat }
    }

    #[inline]
    pub fn inv_inertia_world(&self) -> Mat3 {
        if self.inv_mass <= 0.0 {
            Mat3::ZERO
        } else {
            inv_inertia_world_mat(self.quat, self.inv_inertia_local)
        }
    }

    #[inline]
    pub fn point_velocity(&self, world_offset: Vec3) -> Vec3 {
        self.vel + self.angvel.cross(world_offset)
    }
}

/// World-space inverse inertia tensor `R * diag(inv_inertia_local) * R^T`.
#[inline]
pub fn inv_inertia_world_mat(quat: Quat, inv_inertia_local: Vec3) -> Mat3 {
    let rot = Mat3::from_quat(quat);
    let scaled = Mat3::from_cols(
        rot.x_axis * inv_inertia_local.x,
        rot.y_axis * inv_inertia_local.y,
        rot.z_axis * inv_inertia_local.z,
    );
    scaled * rot.transpose()
}

/// Generalized scalar inverse mass `w = 1/m + (r x n)^T I^-1 (r x n)` (Müller 2020 §3.3).
#[inline]
pub fn generalized_inv_mass(inv_mass: f32, inv_i_world: Mat3, r: Vec3, n: Vec3) -> f32 {
    if inv_mass <= 0.0 {
        return 0.0;
    }
    let rn = r.cross(n);
    inv_mass + rn.dot(inv_i_world * rn)
}

/// Apply an XPBD positional impulse `p` at world lever arm `r` directly to `(pos, quat)`.
#[inline]
pub fn apply_positional_impulse(
    pos: &mut Vec3,
    quat: &mut Quat,
    inv_mass: f32,
    inv_i_world: Mat3,
    r: Vec3,
    p: Vec3,
) {
    if inv_mass <= 0.0 {
        return;
    }
    *pos += p * inv_mass;
    let dw = inv_i_world * r.cross(p);
    let dq = Quat::from_xyzw(dw.x, dw.y, dw.z, 0.0) * *quat;
    *quat = Quat::from_xyzw(
        quat.x + 0.5 * dq.x,
        quat.y + 0.5 * dq.y,
        quat.z + 0.5 * dq.z,
        quat.w + 0.5 * dq.w,
    )
    .normalize();
}

/// Apply an XPBD angular impulse `p` directly to `quat`.
#[inline]
pub fn apply_angular_impulse(quat: &mut Quat, inv_mass: f32, inv_i_world: Mat3, p: Vec3) {
    if inv_mass <= 0.0 {
        return;
    }
    let dw = inv_i_world * p;
    let dq = Quat::from_xyzw(dw.x, dw.y, dw.z, 0.0) * *quat;
    *quat = Quat::from_xyzw(
        quat.x + 0.5 * dq.x,
        quat.y + 0.5 * dq.y,
        quat.z + 0.5 * dq.z,
        quat.w + 0.5 * dq.w,
    )
    .normalize();
}

/// Apply a velocity-level impulse `j` at world lever arm `r` to `(vel, angvel)`.
#[inline]
pub fn apply_velocity_impulse(
    vel: &mut Vec3,
    angvel: &mut Vec3,
    inv_mass: f32,
    inv_i_world: Mat3,
    r: Vec3,
    j: Vec3,
) {
    if inv_mass <= 0.0 {
        return;
    }
    *vel += j * inv_mass;
    *angvel += inv_i_world * r.cross(j);
}

/// Solve an XPBD positional constraint between body A and optional body B along unit direction `n`.
///
/// `err` is the signed scalar violation (`C`). When `unilateral` is true, only negative violations
/// (`err < 0`, i.e., penetration) push A along `+n` and B along `-n`.
/// Returns the Lagrange multiplier increment `d_lambda`.
#[allow(clippy::too_many_arguments)]
pub fn solve_rigid_positional_constraint(
    pos_a: &mut Vec3,
    quat_a: &mut Quat,
    inv_mass_a: f32,
    inv_i_a: Mat3,
    r_a: Vec3,
    mut body_b: Option<(&mut Vec3, &mut Quat, f32, Mat3, Vec3)>,
    n: Vec3,
    err: f32,
    compliance: f32,
    dt: f32,
    lambda: &mut f32,
    unilateral: bool,
) -> f32 {
    let w_a = generalized_inv_mass(inv_mass_a, inv_i_a, r_a, n);
    let w_b = body_b
        .as_ref()
        .map_or(0.0, |(_, _, im, ii, rb)| generalized_inv_mass(*im, *ii, *rb, n));
    let w_sum = w_a + w_b;
    if w_sum <= 1e-12 {
        return 0.0;
    }
    let alpha_tilde = compliance / (dt * dt).max(1e-12);
    let mut d_lambda = (-err - alpha_tilde * *lambda) / (w_sum + alpha_tilde);
    if unilateral {
        let new_lambda = (*lambda + d_lambda).max(0.0);
        d_lambda = new_lambda - *lambda;
        *lambda = new_lambda;
    } else {
        *lambda += d_lambda;
    }
    if d_lambda.abs() <= 1e-14 {
        return 0.0;
    }
    let p = n * d_lambda;
    apply_positional_impulse(pos_a, quat_a, inv_mass_a, inv_i_a, r_a, p);
    if let Some((pos_b, quat_b, im_b, ii_b, r_b)) = body_b.as_mut() {
        apply_positional_impulse(pos_b, quat_b, *im_b, *ii_b, *r_b, -p);
    }
    d_lambda
}

/// Solve an XPBD angular constraint between body A and optional body B along unit axis `n`.
#[allow(clippy::too_many_arguments)]
pub fn solve_rigid_angular_constraint(
    quat_a: &mut Quat,
    inv_mass_a: f32,
    inv_i_a: Mat3,
    mut body_b: Option<(&mut Quat, f32, Mat3)>,
    n: Vec3,
    angle_err: f32,
    compliance: f32,
    dt: f32,
    lambda: &mut f32,
) -> f32 {
    let w_a = if inv_mass_a > 0.0 { n.dot(inv_i_a * n) } else { 0.0 };
    let w_b = body_b
        .as_ref()
        .map_or(0.0, |(_, im, ii)| if *im > 0.0 { n.dot(*ii * n) } else { 0.0 });
    let w_sum = w_a + w_b;
    if w_sum <= 1e-12 {
        return 0.0;
    }
    let alpha_tilde = compliance / (dt * dt).max(1e-12);
    let d_lambda = (-angle_err - alpha_tilde * *lambda) / (w_sum + alpha_tilde);
    *lambda += d_lambda;
    let p = n * d_lambda;
    apply_angular_impulse(quat_a, inv_mass_a, inv_i_a, p);
    if let Some((quat_b, im_b, ii_b)) = body_b.as_mut() {
        apply_angular_impulse(quat_b, *im_b, *ii_b, -p);
    }
    d_lambda
}

/// Solve an XPBD rigid contact position + static Coulomb friction constraint (Müller 2020 §3.5).
///
/// `normal` points from B toward A. `local_a` and `local_b` are the contact points in each
/// body's local frame (`local_b` is world-space when `body_b` is `None`, e.g., ground).
#[allow(clippy::too_many_arguments)]
pub fn solve_rigid_contact_position(
    body_a: &mut RigidBodyState,
    mut body_b: Option<&mut RigidBodyState>,
    local_a: Vec3,
    local_b: Vec3,
    normal: Vec3,
    static_friction: f32,
    dt: f32,
    lambda_n: &mut f32,
    lambda_t: &mut f32,
) {
    let ra = body_a.quat * local_a;
    let pa = body_a.pos + ra;
    let (pb, rb) = match body_b.as_deref() {
        Some(b) => {
            let r = b.quat * local_b;
            (b.pos + r, r)
        }
        None => (local_b, Vec3::ZERO),
    };
    let pen = (pb - pa).dot(normal);
    if pen <= 0.0 {
        return;
    }

    let ii_a = body_a.inv_inertia_world();
    let ii_b = body_b.as_deref().map_or(Mat3::ZERO, RigidBodyState::inv_inertia_world);

    let b_arg = body_b
        .as_deref_mut()
        .map(|b| (&mut b.pos, &mut b.quat, b.inv_mass, ii_b, rb));

    let dl = solve_rigid_positional_constraint(
        &mut body_a.pos,
        &mut body_a.quat,
        body_a.inv_mass,
        ii_a,
        ra,
        b_arg,
        normal,
        -pen,
        0.0,
        dt,
        lambda_n,
        true,
    );

    if dl <= 0.0 || static_friction <= 0.0 {
        return;
    }

    // Static friction: oppose tangential displacement since `prev_pos` / `prev_quat`.
    let ra_now = body_a.quat * local_a;
    let pa_now = body_a.pos + ra_now;
    let pa_prev = body_a.prev_pos + body_a.prev_quat * local_a;
    let (pb_now, pb_prev, rb_now) = match body_b.as_deref() {
        Some(b) => {
            let r = b.quat * local_b;
            (b.pos + r, b.prev_pos + b.prev_quat * local_b, r)
        }
        None => (local_b, local_b, Vec3::ZERO),
    };
    let dp = (pa_now - pa_prev) - (pb_now - pb_prev);
    let dp_t = dp - normal * dp.dot(normal);
    let dp_t_len = dp_t.length();
    if dp_t_len <= 1e-8 {
        return;
    }
    let t_dir = dp_t / dp_t_len;
    let ii_a2 = body_a.inv_inertia_world();
    let ii_b2 = body_b.as_deref().map_or(Mat3::ZERO, RigidBodyState::inv_inertia_world);
    let w_a = generalized_inv_mass(body_a.inv_mass, ii_a2, ra_now, t_dir);
    let w_b = body_b
        .as_deref()
        .map_or(0.0, |b| generalized_inv_mass(b.inv_mass, ii_b2, rb_now, t_dir));
    let w_sum = w_a + w_b;
    if w_sum <= 1e-12 {
        return;
    }
    let d_lt = dp_t_len / w_sum;
    // Coulomb static cone check: only stick if tangential impulse stays within mu * lambda_n.
    if *lambda_t + d_lt <= static_friction * *lambda_n {
        *lambda_t += d_lt;
        let p = -t_dir * d_lt;
        apply_positional_impulse(&mut body_a.pos, &mut body_a.quat, body_a.inv_mass, ii_a2, ra_now, p);
        if let Some(b) = body_b {
            apply_positional_impulse(&mut b.pos, &mut b.quat, b.inv_mass, ii_b2, rb_now, -p);
        }
    }
}

/// Post-solve velocity pass for restitution and dynamic Coulomb friction (Müller 2020 §3.6).
#[allow(clippy::too_many_arguments)]
pub fn solve_rigid_contact_velocity(
    body_a: &mut RigidBodyState,
    mut body_b: Option<&mut RigidBodyState>,
    ra: Vec3,
    rb: Vec3,
    normal: Vec3,
    pre_vn: f32,
    lambda_n: f32,
    restitution: f32,
    dynamic_friction: f32,
    rest_threshold: f32,
    dt: f32,
) {
    if lambda_n <= 0.0 {
        return;
    }
    let ii_a = body_a.inv_inertia_world();
    let ii_b = body_b.as_deref().map_or(Mat3::ZERO, RigidBodyState::inv_inertia_world);

    let va = body_a.point_velocity(ra);
    let vb = body_b.as_deref().map_or(Vec3::ZERO, |b| b.point_velocity(rb));
    let v_rel = va - vb;
    let vn = v_rel.dot(normal);

    // 1. Dynamic Coulomb friction along tangent.
    let vt = v_rel - normal * vn;
    let vt_len = vt.length();
    if vt_len > 1e-8 && dynamic_friction > 0.0 {
        let t = vt / vt_len;
        let w_t = generalized_inv_mass(body_a.inv_mass, ii_a, ra, t)
            + body_b
                .as_deref()
                .map_or(0.0, |b| generalized_inv_mass(b.inv_mass, ii_b, rb, t));
        if w_t > 1e-12 {
            // Normal impulse in velocity units is lambda_n / dt.
            let max_j_t = dynamic_friction * (lambda_n / dt.max(1e-6));
            let j_t = (vt_len / w_t).min(max_j_t);
            let imp = -t * j_t;
            apply_velocity_impulse(&mut body_a.vel, &mut body_a.angvel, body_a.inv_mass, ii_a, ra, imp);
            if let Some(b) = body_b.as_deref_mut() {
                apply_velocity_impulse(&mut b.vel, &mut b.angvel, b.inv_mass, ii_b, rb, -imp);
            }
        }
    }

    // 2. Normal restitution (disabled below `rest_threshold` to eliminate resting jitter).
    let e = if pre_vn < -rest_threshold { restitution } else { 0.0 };
    let target_vn = if e > 0.0 { (-e * pre_vn).max(0.0) } else { 0.0 };
    let dv_n = target_vn - vn;
    if dv_n > 0.0 {
        let w_n = generalized_inv_mass(body_a.inv_mass, ii_a, ra, normal)
            + body_b
                .as_deref()
                .map_or(0.0, |b| generalized_inv_mass(b.inv_mass, ii_b, rb, normal));
        if w_n > 1e-12 {
            let imp = normal * (dv_n / w_n);
            apply_velocity_impulse(&mut body_a.vel, &mut body_a.angvel, body_a.inv_mass, ii_a, ra, imp);
            if let Some(b) = body_b {
                apply_velocity_impulse(&mut b.vel, &mut b.angvel, b.inv_mass, ii_b, rb, -imp);
            }
        }
    }
}

/// Joint constraint between rigid bodies in [`XpbdWorld`].
#[derive(Clone, Debug)]
pub enum RigidJoint {
    /// Pins anchor `local_a` on body `a` to `local_b` on body `b` (or world if `b` is `None`).
    BallSocket {
        a: usize,
        b: Option<usize>,
        local_a: Vec3,
        local_b: Vec3,
        compliance: f32,
    },
    /// Maintains distance `rest_len` between two anchor points.
    Distance {
        a: usize,
        b: Option<usize>,
        local_a: Vec3,
        local_b: Vec3,
        rest_len: f32,
        compliance: f32,
    },
    /// Ball-socket + aligns hinge axes `axis_a` and `axis_b`, with optional angle limits `(min, max)` radians.
    Hinge {
        a: usize,
        b: Option<usize>,
        local_a: Vec3,
        local_b: Vec3,
        axis_a: Vec3,
        axis_b: Vec3,
        compliance: f32,
        limits: Option<(f32, f32)>,
    },
}

#[derive(Clone, Copy)]
struct WorldContact {
    a: usize,
    b: Option<usize>,
    local_a: Vec3,
    local_b: Vec3,
    normal: Vec3,
    pre_vn: f32,
    restitution: f32,
    friction: f32,
    lambda_n: f32,
    lambda_t: f32,
}

/// Unified substepped XPBD simulation world combining rigid bodies (GJK/EPA contacts + joints)
/// and particle-based deformables (distance, bending, tetrahedral volume constraints).
#[derive(Clone, Debug, Default)]
pub struct XpbdWorld {
    pub gravity: Vec3,
    pub ground: bool,
    pub bodies: Vec<RigidBodyState>,
    pub joints: Vec<RigidJoint>,
    pub p_pos: Vec<Vec3>,
    pub p_prev: Vec<Vec3>,
    pub p_vel: Vec<Vec3>,
    pub p_inv_mass: Vec<f32>,
    pub dist_constraints: Vec<DistanceConstraint>,
    pub bend_constraints: Vec<BendingConstraint>,
    pub tet_constraints: Vec<TetVolumeConstraint>,
}

impl XpbdWorld {
    pub fn new(gravity: Vec3, ground: bool) -> Self {
        Self { gravity, ground, ..Default::default() }
    }

    /// Advance the entire unified world by `dt` seconds using `substeps` XPBD substeps.
    pub fn step(&mut self, dt: f32, substeps: usize) {
        let nsub = substeps.max(1);
        let h = dt / nsub as f32;
        let half_h = 0.5 * h;
        let lin_damp = 1.0 / (1.0 + 0.02 * h);
        let ang_damp = 1.0 / (1.0 + 0.08 * h);

        let mut contacts: Vec<WorldContact> = Vec::new();
        let mut dist_lambdas = vec![0.0f32; self.dist_constraints.len()];
        let mut bend_lambdas = vec![0.0f32; self.bend_constraints.len()];
        let mut tet_lambdas = vec![0.0f32; self.tet_constraints.len()];

        for _ in 0..nsub {
            // 1. Predict rigid bodies.
            for b in &mut self.bodies {
                b.prev_pos = b.pos;
                b.prev_quat = b.quat;
                if !b.is_dynamic() {
                    continue;
                }
                b.vel = (b.vel + self.gravity * h) * lin_damp;
                b.angvel *= ang_damp;
                b.pos += b.vel * h;
                let wq = Quat::from_xyzw(b.angvel.x, b.angvel.y, b.angvel.z, 0.0);
                let dq = wq * b.quat;
                b.quat = Quat::from_xyzw(
                    b.quat.x + half_h * dq.x,
                    b.quat.y + half_h * dq.y,
                    b.quat.z + half_h * dq.z,
                    b.quat.w + half_h * dq.w,
                )
                .normalize();
            }

            // 2. Predict particles.
            for i in 0..self.p_pos.len() {
                self.p_prev[i] = self.p_pos[i];
                if self.p_inv_mass[i] <= 0.0 {
                    continue;
                }
                self.p_vel[i] = (self.p_vel[i] + self.gravity * h) * lin_damp;
                self.p_pos[i] += self.p_vel[i] * h;
            }

            // 3. Detect rigid contacts (ground + GJK/EPA pairs).
            contacts.clear();
            self.collect_rigid_contacts(&mut contacts);

            // 4. Solve rigid contacts & joints (XPBD positional + angular).
            for c in &mut contacts {
                let (a_idx, b_idx) = (c.a, c.b);
                if let Some(bi) = b_idx {
                    let (ba, bb) = split_pair_mut(&mut self.bodies, a_idx, bi);
                    solve_rigid_contact_position(
                        ba,
                        Some(bb),
                        c.local_a,
                        c.local_b,
                        c.normal,
                        c.friction,
                        h,
                        &mut c.lambda_n,
                        &mut c.lambda_t,
                    );
                } else {
                    solve_rigid_contact_position(
                        &mut self.bodies[a_idx],
                        None,
                        c.local_a,
                        c.local_b,
                        c.normal,
                        c.friction,
                        h,
                        &mut c.lambda_n,
                        &mut c.lambda_t,
                    );
                }
            }
            self.solve_rigid_joints(h);

            // 5. Solve particle constraints (XPBD compliance with zeroed substep lambdas).
            dist_lambdas.fill(0.0);
            bend_lambdas.fill(0.0);
            tet_lambdas.fill(0.0);
            for (c, lam) in self.dist_constraints.iter().zip(&mut dist_lambdas) {
                let (mut pa, mut pb) = (self.p_pos[c.a], self.p_pos[c.b]);
                solve_distance_xpbd(
                    &mut pa,
                    &mut pb,
                    self.p_inv_mass[c.a],
                    self.p_inv_mass[c.b],
                    c.rest_len,
                    c.compliance,
                    h,
                    lam,
                );
                self.p_pos[c.a] = pa;
                self.p_pos[c.b] = pb;
            }
            for (c, lam) in self.bend_constraints.iter().zip(&mut bend_lambdas) {
                let (mut p0, mut p1, mut p2, mut p3) = (
                    self.p_pos[c.p0],
                    self.p_pos[c.p1],
                    self.p_pos[c.p2],
                    self.p_pos[c.p3],
                );
                let w = [
                    self.p_inv_mass[c.p0],
                    self.p_inv_mass[c.p1],
                    self.p_inv_mass[c.p2],
                    self.p_inv_mass[c.p3],
                ];
                solve_bending_xpbd(
                    &mut p0,
                    &mut p1,
                    &mut p2,
                    &mut p3,
                    w,
                    c.rest_angle,
                    c.compliance,
                    h,
                    lam,
                );
                self.p_pos[c.p0] = p0;
                self.p_pos[c.p1] = p1;
                self.p_pos[c.p2] = p2;
                self.p_pos[c.p3] = p3;
            }
            for (c, lam) in self.tet_constraints.iter().zip(&mut tet_lambdas) {
                solve_tet_volume_xpbd(&mut self.p_pos, &self.p_inv_mass, c, h, lam);
            }
            if self.ground {
                for i in 0..self.p_pos.len() {
                    if self.p_inv_mass[i] > 0.0 && self.p_pos[i].z < 0.0 {
                        self.p_pos[i].z = 0.0;
                    }
                }
            }

            // 6. Derive velocities from position deltas (Müller 2020 Alg. 2).
            let inv_h = 1.0 / h.max(1e-8);
            for b in &mut self.bodies {
                if !b.is_dynamic() {
                    continue;
                }
                b.vel = (b.pos - b.prev_pos) * inv_h;
                let mut dq = b.quat * b.prev_quat.conjugate();
                if dq.w < 0.0 {
                    dq = -dq;
                }
                b.angvel = Vec3::new(dq.x, dq.y, dq.z) * (2.0 * inv_h);
            }
            for i in 0..self.p_pos.len() {
                if self.p_inv_mass[i] > 0.0 {
                    self.p_vel[i] = (self.p_pos[i] - self.p_prev[i]) * inv_h;
                }
            }

            // 7. Velocity pass for restitution and dynamic Coulomb friction.
            let rest_thresh = (2.0 * self.gravity.length() * h).max(0.5);
            for c in &contacts {
                if c.lambda_n <= 0.0 {
                    continue;
                }
                if let Some(bi) = c.b {
                    let (ba, bb) = split_pair_mut(&mut self.bodies, c.a, bi);
                    let ra = ba.quat * c.local_a;
                    let rb = bb.quat * c.local_b;
                    solve_rigid_contact_velocity(
                        ba,
                        Some(bb),
                        ra,
                        rb,
                        c.normal,
                        c.pre_vn,
                        c.lambda_n,
                        c.restitution,
                        c.friction,
                        rest_thresh,
                        h,
                    );
                } else {
                    let ba = &mut self.bodies[c.a];
                    let ra = ba.quat * c.local_a;
                    solve_rigid_contact_velocity(
                        ba,
                        None,
                        ra,
                        Vec3::ZERO,
                        c.normal,
                        c.pre_vn,
                        c.lambda_n,
                        c.restitution,
                        c.friction,
                        rest_thresh,
                        h,
                    );
                }
            }
        }
    }

    fn collect_rigid_contacts(&self, out: &mut Vec<WorldContact>) {
        let n = self.bodies.len();
        let aabbs: Vec<(Vec3, Vec3)> = self
            .bodies
            .iter()
            .map(|b| b.shape.aabb(&b.transform()))
            .collect();

        let mut manifold = Vec::with_capacity(4);
        for i in 0..n {
            let a = &self.bodies[i];
            let xa = a.transform();
            if self.ground && a.is_dynamic() && aabbs[i].0.z < 0.0 {
                self.collect_ground_contacts(i, a, &xa, out);
            }
            for j in (i + 1)..n {
                let b = &self.bodies[j];
                if !a.is_dynamic() && !b.is_dynamic() {
                    continue;
                }
                if aabbs[i].1.cmplt(aabbs[j].0).any() || aabbs[j].1.cmplt(aabbs[i].0).any() {
                    continue;
                }
                let xb = b.transform();
                let Some(epa) = gjk_epa(&a.shape, &xa, &b.shape, &xb) else { continue };
                if epa.depth <= 0.0 || !epa.normal.is_finite() {
                    continue;
                }
                manifold.clear();
                if let (
                    ConvexShape::Box { half_extents: ha },
                    ConvexShape::Box { half_extents: hb },
                ) = (&a.shape, &b.shape)
                {
                    box_face_manifold(
                        a.pos,
                        Mat3::from_quat(a.quat),
                        *ha,
                        b.pos,
                        Mat3::from_quat(b.quat),
                        *hb,
                        &epa,
                        &mut manifold,
                    );
                } else {
                    manifold.push(epa);
                }
                let restitution = a.restitution.max(b.restitution);
                let friction = (a.friction * b.friction).sqrt();
                for c in &manifold {
                    let ra = c.point_a - a.pos;
                    let rb = c.point_b - b.pos;
                    let pre_vn = (a.point_velocity(ra) - b.point_velocity(rb)).dot(c.normal);
                    out.push(WorldContact {
                        a: i,
                        b: Some(j),
                        local_a: a.quat.conjugate() * ra,
                        local_b: b.quat.conjugate() * rb,
                        normal: c.normal,
                        pre_vn,
                        restitution,
                        friction,
                        lambda_n: 0.0,
                        lambda_t: 0.0,
                    });
                }
            }
        }
    }

    fn collect_ground_contacts(
        &self,
        idx: usize,
        a: &RigidBodyState,
        xa: &Transform,
        out: &mut Vec<WorldContact>,
    ) {
        let mut push_pt = |world_pt: Vec3| {
            if world_pt.z < 0.0 {
                let ra = world_pt - a.pos;
                let pre_vn = a.point_velocity(ra).dot(Vec3::Z);
                out.push(WorldContact {
                    a: idx,
                    b: None,
                    local_a: a.quat.conjugate() * ra,
                    local_b: Vec3::new(world_pt.x, world_pt.y, 0.0),
                    normal: Vec3::Z,
                    pre_vn,
                    restitution: a.restitution,
                    friction: a.friction,
                    lambda_n: 0.0,
                    lambda_t: 0.0,
                });
            }
        };

        match &a.shape {
            ConvexShape::Sphere { radius } => {
                push_pt(a.pos - Vec3::Z * *radius);
            }
            ConvexShape::Capsule { half_height, radius } => {
                let axis = a.quat * Vec3::Z;
                push_pt(a.pos + axis * *half_height - Vec3::Z * *radius);
                push_pt(a.pos - axis * *half_height - Vec3::Z * *radius);
            }
            ConvexShape::Box { half_extents } => {
                let rot = Mat3::from_quat(a.quat);
                for sx in [-1.0f32, 1.0] {
                    for sy in [-1.0f32, 1.0] {
                        for sz in [-1.0f32, 1.0] {
                            let local = Vec3::new(
                                sx * half_extents.x,
                                sy * half_extents.y,
                                sz * half_extents.z,
                            );
                            push_pt(a.pos + rot * local);
                        }
                    }
                }
            }
            ConvexShape::ConvexHull(verts) => {
                for &v in verts {
                    push_pt(xa.transform_point(v));
                }
            }
        }
    }

    fn solve_rigid_joints(&mut self, h: f32) {
        for j in 0..self.joints.len() {
            match self.joints[j].clone() {
                RigidJoint::BallSocket { a, b, local_a, local_b, compliance } => {
                    self.solve_anchor_alignment(a, b, local_a, local_b, compliance, h);
                }
                RigidJoint::Distance { a, b, local_a, local_b, rest_len, compliance } => {
                    let (pa, ra) = {
                        let ba = &self.bodies[a];
                        let r = ba.quat * local_a;
                        (ba.pos + r, r)
                    };
                    let (pb, rb) = match b {
                        Some(bi) => {
                            let bb = &self.bodies[bi];
                            let r = bb.quat * local_b;
                            (bb.pos + r, r)
                        }
                        None => (local_b, Vec3::ZERO),
                    };
                    let d = pa - pb;
                    let len = d.length();
                    if len > 1e-7 {
                        let n = d / len;
                        let err = len - rest_len;
                        let mut lam = 0.0;
                        if let Some(bi) = b {
                            let (ba, bb) = split_pair_mut(&mut self.bodies, a, bi);
                            let ii_a = ba.inv_inertia_world();
                            let ii_b = bb.inv_inertia_world();
                            solve_rigid_positional_constraint(
                                &mut ba.pos,
                                &mut ba.quat,
                                ba.inv_mass,
                                ii_a,
                                ra,
                                Some((&mut bb.pos, &mut bb.quat, bb.inv_mass, ii_b, rb)),
                                n,
                                err,
                                compliance,
                                h,
                                &mut lam,
                                false,
                            );
                        } else {
                            let ba = &mut self.bodies[a];
                            let ii_a = ba.inv_inertia_world();
                            solve_rigid_positional_constraint(
                                &mut ba.pos,
                                &mut ba.quat,
                                ba.inv_mass,
                                ii_a,
                                ra,
                                None,
                                n,
                                err,
                                compliance,
                                h,
                                &mut lam,
                                false,
                            );
                        }
                    }
                }
                RigidJoint::Hinge { a, b, local_a, local_b, axis_a, axis_b, compliance, limits } => {
                    self.solve_anchor_alignment(a, b, local_a, local_b, compliance, h);
                    let wa = (self.bodies[a].quat * axis_a).normalize_or(Vec3::Z);
                    let wb = match b {
                        Some(bi) => (self.bodies[bi].quat * axis_b).normalize_or(Vec3::Z),
                        None => axis_b.normalize_or(Vec3::Z),
                    };
                    // Align hinge axes: cross product gives rotation error vector perpendicular to both.
                    let swing = wa.cross(wb);
                    let swing_len = swing.length();
                    if swing_len > 1e-7 {
                        let n = swing / swing_len;
                        let angle = swing_len.clamp(0.0, 1.0).asin();
                        let mut lam = 0.0;
                        if let Some(bi) = b {
                            let (ba, bb) = split_pair_mut(&mut self.bodies, a, bi);
                            let ii_a = ba.inv_inertia_world();
                            let ii_b = bb.inv_inertia_world();
                            solve_rigid_angular_constraint(
                                &mut ba.quat,
                                ba.inv_mass,
                                ii_a,
                                Some((&mut bb.quat, bb.inv_mass, ii_b)),
                                n,
                                -angle,
                                compliance,
                                h,
                                &mut lam,
                            );
                        } else {
                            let ba = &mut self.bodies[a];
                            let ii_a = ba.inv_inertia_world();
                            solve_rigid_angular_constraint(
                                &mut ba.quat,
                                ba.inv_mass,
                                ii_a,
                                None,
                                n,
                                -angle,
                                compliance,
                                h,
                                &mut lam,
                            );
                        }
                    }
                    if let Some((lo, hi)) = limits {
                        let ref_a = perpendicular_unit(axis_a);
                        let ref_b = perpendicular_unit(axis_b);
                        let ra_w = self.bodies[a].quat * ref_a;
                        let rb_w = match b {
                            Some(bi) => self.bodies[bi].quat * ref_b,
                            None => ref_b,
                        };
                        let ax = (self.bodies[a].quat * axis_a).normalize_or(Vec3::Z);
                        let angle = rb_w.cross(ra_w).dot(ax).atan2(rb_w.dot(ra_w));
                        let err = if angle < lo {
                            angle - lo
                        } else if angle > hi {
                            angle - hi
                        } else {
                            0.0
                        };
                        if err.abs() > 1e-6 {
                            let mut lam = 0.0;
                            if let Some(bi) = b {
                                let (ba, bb) = split_pair_mut(&mut self.bodies, a, bi);
                                let ii_a = ba.inv_inertia_world();
                                let ii_b = bb.inv_inertia_world();
                                solve_rigid_angular_constraint(
                                    &mut ba.quat,
                                    ba.inv_mass,
                                    ii_a,
                                    Some((&mut bb.quat, bb.inv_mass, ii_b)),
                                    ax,
                                    err,
                                    compliance,
                                    h,
                                    &mut lam,
                                );
                            } else {
                                let ba = &mut self.bodies[a];
                                let ii_a = ba.inv_inertia_world();
                                solve_rigid_angular_constraint(
                                    &mut ba.quat,
                                    ba.inv_mass,
                                    ii_a,
                                    None,
                                    ax,
                                    err,
                                    compliance,
                                    h,
                                    &mut lam,
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    fn solve_anchor_alignment(
        &mut self,
        a: usize,
        b: Option<usize>,
        local_a: Vec3,
        local_b: Vec3,
        compliance: f32,
        h: f32,
    ) {
        let ra = self.bodies[a].quat * local_a;
        let pa = self.bodies[a].pos + ra;
        let (pb, rb) = match b {
            Some(bi) => {
                let r = self.bodies[bi].quat * local_b;
                (self.bodies[bi].pos + r, r)
            }
            None => (local_b, Vec3::ZERO),
        };
        let diff = pa - pb;
        let len = diff.length();
        if len <= 1e-7 {
            return;
        }
        let n = diff / len;
        let mut lam = 0.0;
        if let Some(bi) = b {
            let (ba, bb) = split_pair_mut(&mut self.bodies, a, bi);
            let ii_a = ba.inv_inertia_world();
            let ii_b = bb.inv_inertia_world();
            solve_rigid_positional_constraint(
                &mut ba.pos,
                &mut ba.quat,
                ba.inv_mass,
                ii_a,
                ra,
                Some((&mut bb.pos, &mut bb.quat, bb.inv_mass, ii_b, rb)),
                n,
                len,
                compliance,
                h,
                &mut lam,
                false,
            );
        } else {
            let ba = &mut self.bodies[a];
            let ii_a = ba.inv_inertia_world();
            solve_rigid_positional_constraint(
                &mut ba.pos,
                &mut ba.quat,
                ba.inv_mass,
                ii_a,
                ra,
                None,
                n,
                len,
                compliance,
                h,
                &mut lam,
                false,
            );
        }
    }
}

#[inline]
fn split_pair_mut<T>(slice: &mut [T], i: usize, j: usize) -> (&mut T, &mut T) {
    assert_ne!(i, j);
    if i < j {
        let (lo, hi) = slice.split_at_mut(j);
        (&mut lo[i], &mut hi[0])
    } else {
        let (lo, hi) = slice.split_at_mut(i);
        (&mut hi[0], &mut lo[j])
    }
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;

    fn octahedron_hull(r: f32) -> ConvexShape {
        ConvexShape::ConvexHull(vec![
            Vec3::new(r, 0.0, 0.0),
            Vec3::new(-r, 0.0, 0.0),
            Vec3::new(0.0, r, 0.0),
            Vec3::new(0.0, -r, 0.0),
            Vec3::new(0.0, 0.0, r),
            Vec3::new(0.0, 0.0, -r),
        ])
    }

    #[test]
    fn gjk_epa_spheres_separated_and_colliding() {
        let s1 = ConvexShape::Sphere { radius: 1.0 };
        let s2 = ConvexShape::Sphere { radius: 1.0 };

        // Separated
        assert!(gjk_epa(&s1, &Transform::from_pos(Vec3::new(0.0, 0.0, 2.5)), &s2, &Transform::IDENTITY).is_none());

        // Overlapping by 0.5 along Z
        let c = gjk_epa(&s1, &Transform::from_pos(Vec3::new(0.0, 0.0, 1.5)), &s2, &Transform::IDENTITY)
            .expect("overlapping spheres must collide");
        assert!(c.normal.is_finite() && c.depth.is_finite());
        assert!((c.depth - 0.5).abs() < 1e-3, "depth = {}", c.depth);
        assert!(c.normal.distance(Vec3::Z) < 1e-2, "normal = {:?}", c.normal);
        assert!((c.point_b - c.point_a - c.normal * c.depth).length() < 1e-2);

        // Concentric spheres (degenerate origin-on-simplex stress test: no NaNs, positive depth)
        let cc = gjk_epa(&s1, &Transform::IDENTITY, &s2, &Transform::IDENTITY)
            .expect("concentric spheres must collide");
        assert!(cc.normal.is_finite() && cc.depth.is_finite());
        assert!(cc.depth > 1.8 && cc.depth <= 2.01, "concentric depth = {}", cc.depth);
    }

    #[test]
    fn gjk_epa_rotated_boxes_face_and_edge_edge() {
        let bx = ConvexShape::Box { half_extents: Vec3::splat(1.0) };

        // 45-degree rotated box corner poking into axis-aligned box:
        // Half-diagonal of 2x2 square in XY is sqrt(2) = 1.4142135.
        // Place rotated box at x = 2.1 -> overlap = 1.0 + sqrt(2) - 2.1 = 0.3142135.
        let rot45 = Quat::from_rotation_z(std::f32::consts::FRAC_PI_4);
        let c = gjk_epa(
            &bx,
            &Transform::new(Vec3::new(2.1, 0.0, 0.0), rot45),
            &bx,
            &Transform::IDENTITY,
        )
        .expect("rotated box must collide");
        let want_depth = 1.0 + std::f32::consts::SQRT_2 - 2.1;
        assert!((c.depth - want_depth).abs() < 1e-3, "depth {} vs {want_depth}", c.depth);
        assert!(c.normal.distance(Vec3::X) < 1e-2, "normal = {:?}", c.normal);

        // Separated rotated box
        assert!(gjk_epa(
            &bx,
            &Transform::new(Vec3::new(2.5, 0.0, 0.0), rot45),
            &bx,
            &Transform::IDENTITY
        )
        .is_none());

        // Crossed beams (pure edge-edge collision where ZERO corners are inside the other box!)
        let beam = ConvexShape::Box { half_extents: Vec3::new(3.0, 0.25, 0.25) };
        let beam_a_xf = Transform::new(Vec3::new(0.0, 0.0, 0.4), Quat::IDENTITY);
        let beam_b_xf = Transform::new(Vec3::ZERO, Quat::from_rotation_z(std::f32::consts::FRAC_PI_2));
        let edge_c = gjk_epa(&beam, &beam_a_xf, &beam, &beam_b_xf)
            .expect("crossed beams edge-edge must collide");
        assert!((edge_c.depth - 0.1).abs() < 1e-3, "edge-edge depth = {}", edge_c.depth);
        assert!(edge_c.normal.distance(Vec3::Z) < 1e-2, "edge-edge normal = {:?}", edge_c.normal);
    }

    #[test]
    fn gjk_epa_capsules_and_convex_hulls() {
        let cap = ConvexShape::Capsule { half_height: 1.0, radius: 0.4 };
        let bx = ConvexShape::Box { half_extents: Vec3::splat(1.0) };

        // Vertical capsule resting into top face of box at z = 1.0:
        // Capsule bottom is at pos.z - (1.0 + 0.4) = pos.z - 1.4. At z = 2.2 -> depth = 0.2.
        let c = gjk_epa(&cap, &Transform::from_pos(Vec3::new(0.0, 0.0, 2.2)), &bx, &Transform::IDENTITY)
            .expect("capsule-box must collide");
        assert!((c.depth - 0.2).abs() < 1e-3, "capsule-box depth = {}", c.depth);
        assert!(c.normal.distance(Vec3::Z) < 1e-2, "normal = {:?}", c.normal);

        // Separated capsule-box
        assert!(gjk_epa(&cap, &Transform::from_pos(Vec3::new(0.0, 0.0, 2.6)), &bx, &Transform::IDENTITY).is_none());

        // Convex hull (octahedron) vs rotated convex hull:
        // True minimum translation is along a tilted face normal (~0.4 / sqrt(3) ~ 0.23..0.26).
        let h1 = octahedron_hull(1.0);
        let h2 = octahedron_hull(1.0);
        let xf1 = Transform::new(Vec3::new(0.0, 0.0, 1.6), Quat::from_rotation_z(0.3));
        let ch = gjk_epa(&h1, &xf1, &h2, &Transform::IDENTITY)
            .expect("overlapping convex hulls must collide");
        assert!(ch.normal.is_finite() && ch.depth.is_finite());
        assert!(ch.depth > 0.2 && ch.depth < 0.4, "hull depth = {}", ch.depth);
        // Shifting h1 by normal * (depth + eps) must cleanly separate them, while (depth - eps) still overlaps.
        let sep_xf = Transform::new(xf1.pos + ch.normal * (ch.depth + 2e-3), xf1.rot);
        assert!(gjk_epa(&h1, &sep_xf, &h2, &Transform::IDENTITY).is_none(), "MTV failed to separate hulls");
        let still_xf = Transform::new(xf1.pos + ch.normal * (ch.depth - 1e-2), xf1.rot);
        assert!(gjk_epa(&h1, &still_xf, &h2, &Transform::IDENTITY).is_some(), "MTV overestimated depth");
    }

    #[test]
    fn xpbd_distance_and_bending_constraints_converge() {
        // Distance constraint with zero compliance is exact in one step.
        let mut pa = Vec3::ZERO;
        let mut pb = Vec3::new(2.0, 0.0, 0.0);
        let mut lam = 0.0;
        solve_distance_xpbd(&mut pa, &mut pb, 1.0, 1.0, 1.0, 0.0, 1.0 / 60.0, &mut lam);
        assert!((pa.distance(pb) - 1.0).abs() < 1e-6);

        // Dihedral bending flattens a folded wing back to 0 radians while preserving centroid.
        let mut p0 = Vec3::new(0.0, 0.0, 0.0);
        let mut p1 = Vec3::new(1.0, 0.0, 0.0);
        let mut p2 = Vec3::new(0.5, 0.8, 0.6);
        let mut p3 = Vec3::new(0.5, -0.8, 0.6);
        let cm_before = (p0 + p1 + p2 + p3) * 0.25;
        let angle_before = dihedral_angle(p0, p1, p2, p3).unwrap().abs();
        assert!(angle_before > 0.5);
        for _ in 0..20 {
            let mut lam = 0.0;
            solve_bending_xpbd(
                &mut p0,
                &mut p1,
                &mut p2,
                &mut p3,
                [1.0, 1.0, 1.0, 1.0],
                0.0,
                0.0,
                1.0 / 60.0,
                &mut lam,
            );
        }
        let angle_after = dihedral_angle(p0, p1, p2, p3).unwrap().abs();
        let cm_after = (p0 + p1 + p2 + p3) * 0.25;
        assert!(angle_after < 1e-3, "bending did not flatten: {angle_after}");
        assert!(cm_before.distance(cm_after) < 1e-5, "linear momentum violated");
    }

    #[test]
    fn xpbd_tet_volume_restores_squashed_tetrahedron() {
        let rest = [
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::new(0.0, 0.0, 1.0),
        ];
        let v0 = tet_signed_volume(rest[0], rest[1], rest[2], rest[3]);
        let mut x = rest.to_vec();
        x[3].z = 0.2; // squashed to 20% volume
        let inv_m = [1.0; 4];
        let c = TetVolumeConstraint { idx: [0, 1, 2, 3], rest_vol: v0, compliance: 0.0 };
        for _ in 0..10 {
            let mut lam = 0.0;
            solve_tet_volume_xpbd(&mut x, &inv_m, &c, 1.0 / 60.0, &mut lam);
        }
        let v_now = tet_signed_volume(x[0], x[1], x[2], x[3]);
        assert!((v_now - v0).abs() < 1e-5, "vol {v_now} vs {v0}");
    }

    #[test]
    fn xpbd_world_rigid_box_stack_and_ball_socket_joint() {
        let mut world = XpbdWorld::new(Vec3::new(0.0, 0.0, -9.81), true);
        let bx = ConvexShape::Box { half_extents: Vec3::splat(0.5) };
        for i in 0..4 {
            let mut body = RigidBodyState::new(
                Vec3::new(0.0, 0.0, 0.5 + i as f32 * 1.01),
                Quat::IDENTITY,
                1.0,
                bx.clone(),
            );
            body.restitution = 0.0;
            body.friction = 0.8;
            world.bodies.push(body);
        }
        for _ in 0..120 {
            world.step(1.0 / 60.0, 8);
        }
        for (i, b) in world.bodies.iter().enumerate() {
            let want_z = 0.5 + i as f32;
            assert!(b.pos.is_finite());
            assert!((b.pos.z - want_z).abs() < 0.08, "box {i} z = {} (want {want_z})", b.pos.z);
            assert!(b.pos.x.abs() < 0.1 && b.pos.y.abs() < 0.1, "box {i} tipped: {:?}", b.pos);
        }

        // Ball-socket pendulum preserves exact arm length.
        let mut pworld = XpbdWorld::new(Vec3::new(0.0, 0.0, -9.81), false);
        let pivot = Vec3::new(0.0, 0.0, 5.0);
        pworld.bodies.push(RigidBodyState::new(
            pivot + Vec3::new(2.0, 0.0, 0.0),
            Quat::IDENTITY,
            1.0,
            ConvexShape::Sphere { radius: 0.3 },
        ));
        pworld.joints.push(RigidJoint::BallSocket {
            a: 0,
            b: None,
            local_a: Vec3::new(-2.0, 0.0, 0.0),
            local_b: pivot,
            compliance: 0.0,
        });
        let mut lowest_z = f32::MAX;
        for _ in 0..90 {
            pworld.step(1.0 / 60.0, 8);
            let d = pworld.bodies[0].pos.distance(pivot);
            assert!((d - 2.0).abs() < 0.05, "pendulum stretched: {d}");
            lowest_z = lowest_z.min(pworld.bodies[0].pos.z);
        }
        assert!(lowest_z < 3.2, "pendulum must swing down to ~3.0: {lowest_z}");
    }
}
