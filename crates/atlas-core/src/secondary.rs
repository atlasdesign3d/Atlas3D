//! Issue #22: bounded, start-frame replay; never carries state between samples.
use crate::{
    anim::{FCurve, Interp},
    rig::Armature,
    scene::{ObjId, Scene},
    sim::{CacheKind, SimCache},
};
use glam::{Mat3, Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Spring {
    pub stiffness: f32,
    pub damping: f32,
    pub gravity: f32,
}
impl Default for Spring {
    fn default() -> Self {
        Self {
            stiffness: 40.0,
            damping: 0.2,
            gravity: 1.0,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Cloth {
    pub pins: Vec<usize>,
    pub stiffness: f32,
    pub damping: f32,
    pub gravity: f32,
    /// Dihedral bending stiffness in `[0, 1]` (XPBD bending constraint).
    pub bending: f32,
    /// Enable spatial-hash cloth self-collision.
    pub self_collision: bool,
    /// Minimum separation for self-collision (`0.0` = automatic from mean edge length).
    pub thickness: f32,
}
impl Default for Cloth {
    fn default() -> Self {
        Self {
            pins: vec![0],
            stiffness: 0.9,
            damping: 0.1,
            gravity: 1.0,
            bending: 0.25,
            self_collision: false,
            thickness: 0.0,
        }
    }
}
/// Local-space segment; coincident ends make a sphere. Transforms follow animation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Capsule {
    pub a: Vec3,
    pub b: Vec3,
    pub radius: f32,
}
impl Default for Capsule {
    fn default() -> Self {
        Self {
            a: Vec3::ZERO,
            b: Vec3::Z,
            radius: 0.5,
        }
    }
}
const MAX_VERTS: usize = 2000;
const MAX_STEPS: usize = 14400;
fn unit(x: f32, default: f32) -> f32 {
    if x.is_finite() {
        x.clamp(0.0, 1.0)
    } else {
        default
    }
}
#[derive(Clone, Copy)]
struct WorldCapsule {
    a: Vec3,
    ab: Vec3,
    inv_ab_len_sq: f32,
    r: f32,
    r_sq: f32,
    aabb_min: Vec3,
    aabb_max: Vec3,
}

fn collect_colliders(scene: &Scene, out: &mut Vec<WorldCapsule>) {
    out.clear();
    for o in &scene.objects {
        if let Some(c) = &o.sim.secondary_collider {
            let w = scene.world_matrix(o.id);
            let a = w.transform_point3(c.a);
            let b = w.transform_point3(c.b);
            let r = c.radius.clamp(0.0, 100.0)
                * w.to_scale_rotation_translation().0.abs().max_element();
            let ab = b - a;
            let inv_ab_len_sq = 1.0 / ab.length_squared().max(1e-10);
            let ext = Vec3::splat(r);
            out.push(WorldCapsule {
                a,
                ab,
                inv_ab_len_sq,
                r,
                r_sq: r * r,
                aabb_min: a.min(b) - ext,
                aabb_max: a.max(b) + ext,
            });
        }
    }
}

#[inline]
fn collide_capsules(p: &mut Vec3, capsules: &[WorldCapsule], ground: bool) {
    for c in capsules {
        if p.x < c.aabb_min.x
            || p.x > c.aabb_max.x
            || p.y < c.aabb_min.y
            || p.y > c.aabb_max.y
            || p.z < c.aabb_min.z
            || p.z > c.aabb_max.z
        {
            continue;
        }
        let t = ((*p - c.a).dot(c.ab) * c.inv_ab_len_sq).clamp(0.0, 1.0);
        let q = c.a + c.ab * t;
        let d = *p - q;
        let d2 = d.length_squared();
        if d2 < c.r_sq {
            let dir = if d2 > 1e-12 {
                d * d2.sqrt().recip()
            } else {
                Vec3::X
            };
            *p = q + dir * c.r;
        }
    }
    if ground && p.z < 0.0 {
        p.z = 0.0;
    }
}

#[cfg(test)]
fn collide(p: &mut Vec3, scene: &Scene) {
    let mut caps = Vec::new();
    collect_colliders(scene, &mut caps);
    collide_capsules(p, &caps, scene.physics_ground);
}

fn scene_is_static(scene: &Scene) -> bool {
    scene.markers.is_empty()
        && scene.objects.iter().all(|o| {
            o.action.curves.is_empty()
                && o.strips.is_empty()
                && o.nla_base.is_empty()
                && o.drivers.is_empty()
                && o.constraints.is_empty()
                && !o.constraint_state.applied
                && o.attachments.is_empty()
                && !crate::constraints::has_rig(o)
                && o.shake.intensity == 0.0
        })
}

fn bone_topo_order(arm: &Armature) -> Vec<usize> {
    let n = arm.bones.len();
    let mut depth = vec![0usize; n];
    let mut state = vec![0u8; n];
    let mut stack = Vec::new();
    for i in 0..n {
        if state[i] == 2 {
            continue;
        }
        stack.clear();
        let mut cur = Some(i);
        while let Some(idx) = cur {
            if state[idx] != 0 || stack.len() >= 256 {
                break;
            }
            state[idx] = 1;
            stack.push(idx);
            cur = arm.bones[idx].parent;
        }
        let base_d = match cur {
            Some(p) if state[p] == 2 => depth[p] + 1,
            _ => 0,
        };
        for (d, &idx) in (base_d..).zip(stack.iter().rev()) {
            depth[idx] = d;
            state[idx] = 2;
        }
    }
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by_key(|&i| depth[i]);
    order
}

fn schedule(scene: &Scene, frame: f32) -> Result<(usize, f32), String> {
    let fps = scene.fps.clamp(1, 240) as f32;
    let dt = 1.0 / (fps * (120.0 / fps).ceil());
    let seconds = (frame.clamp(
        scene.frame_start as f32,
        scene.frame_end.max(scene.frame_start) as f32,
    ) - scene.frame_start as f32)
        / fps;
    let steps = (seconds / dt).ceil() as usize;
    if steps > MAX_STEPS {
        return Err("Secondary simulation exceeds 14400 substeps".into());
    }
    Ok((steps, dt))
}

struct SpringParam {
    stiffness: f32,
    damp_mul: f32,
    grav: Vec3,
    rest_vec: Vec3,
    rest_dir: Vec3,
}

struct SpringStepper {
    id: ObjId,
    dt2: f32,
    is_static: bool,
    has_ik_or_rest_mat: bool,
    posed: Scene,
    static_world: Mat4,
    static_base_pose: Vec<(Vec3, Vec3, Vec3)>,
    order: Vec<usize>,
    springs: Vec<Option<SpringParam>>,
    tips: Vec<Vec3>,
    prev: Vec<Vec3>,
    result: Armature,
    globals: Vec<Mat4>,
}

impl SpringStepper {
    fn new(scene: &Scene, id: ObjId, dt: f32) -> Result<Self, String> {
        let source = scene
            .get(id)
            .and_then(|o| o.armature())
            .ok_or("Select an armature")?;
        if source.bones.len() > 256 {
            return Err("Spring bone limit is 256".into());
        }
        let is_static = scene_is_static(scene);
        let mut posed = scene.clone();
        posed.apply_animation(scene.frame_start as f32);
        let initial = posed.get(id).unwrap().armature().unwrap();
        let w = posed.world_matrix(id);
        let tips: Vec<Vec3> = initial
            .solved_endpoints()
            .iter()
            .map(|(_, t)| w.transform_point3(*t))
            .collect();
        let prev = tips.clone();
        let result = initial.clone();
        let order = bone_topo_order(source);
        let has_ik_or_rest_mat = !source.ik.is_empty()
            || source.bones.iter().any(|b| b.rest_matrix.is_some());
        let dt_damp = dt * 60.0;
        let springs: Vec<Option<SpringParam>> = source
            .bones
            .iter()
            .map(|b| {
                let p = b.spring.as_ref()?;
                let stiffness = if p.stiffness.is_finite() {
                    p.stiffness.clamp(0.0, 200.0)
                } else {
                    40.0
                };
                let gravity = if p.gravity.is_finite() {
                    p.gravity.clamp(-10.0, 10.0)
                } else {
                    1.0
                };
                let rest_vec = b.tail - b.head;
                Some(SpringParam {
                    stiffness,
                    damp_mul: (1.0 - unit(p.damping, 0.2)).powf(dt_damp),
                    grav: scene.gravity * gravity,
                    rest_vec,
                    rest_dir: rest_vec.normalize_or(Vec3::Z),
                })
            })
            .collect();
        let static_base_pose = if is_static {
            let mut base = initial.clone();
            if has_ik_or_rest_mat {
                let solved = base.solved_globals();
                for &i in &order {
                    let parent = base.bones[i]
                        .parent
                        .map(|p| solved[p])
                        .unwrap_or(Mat4::IDENTITY);
                    base.bones[i].set_quat(
                        (parent.inverse() * solved[i])
                            .to_scale_rotation_translation()
                            .1,
                    );
                }
            }
            base.bones.iter().map(|b| (b.loc, b.rot, b.scale)).collect()
        } else {
            Vec::new()
        };
        let n = source.bones.len();
        Ok(Self {
            id,
            dt2: dt * dt,
            is_static,
            has_ik_or_rest_mat,
            posed,
            static_world: w,
            static_base_pose,
            order,
            springs,
            tips,
            prev,
            result,
            globals: vec![Mat4::IDENTITY; n],
        })
    }

    fn step_at(&mut self, eval_frame: f32) {
        let w = if self.is_static {
            for (b, &(loc, rot, scale)) in
                self.result.bones.iter_mut().zip(&self.static_base_pose)
            {
                b.loc = loc;
                b.rot = rot;
                b.scale = scale;
            }
            self.result.ik.clear();
            self.static_world
        } else {
            self.posed.apply_animation(eval_frame);
            let w = self.posed.world_matrix(self.id);
            let posed_arm = self.posed.get(self.id).unwrap().armature().unwrap();
            for (dst, src) in self.result.bones.iter_mut().zip(&posed_arm.bones) {
                dst.loc = src.loc;
                dst.rot = src.rot;
                dst.scale = src.scale;
            }
            if self.has_ik_or_rest_mat {
                self.result.ik.clone_from(&posed_arm.ik);
                let solved = self.result.solved_globals();
                for &i in &self.order {
                    let parent = self.result.bones[i]
                        .parent
                        .map(|p| solved[p])
                        .unwrap_or(Mat4::IDENTITY);
                    self.result.bones[i].set_quat(
                        (parent.inverse() * solved[i])
                            .to_scale_rotation_translation()
                            .1,
                    );
                }
            }
            self.result.ik.clear();
            w
        };
        for &i in &self.order {
            let gp = self.result.bones[i]
                .parent
                .map_or(Mat4::IDENTITY, |p| self.globals[p]);
            let mut gi = gp * self.result.pose_local(i);
            if let Some(sp) = &self.springs[i] {
                let m = w * gi;
                let head = m.w_axis.truncate();
                let target = m.transform_point3(sp.rest_vec);
                let len = target.distance(head);
                let next = self.tips[i]
                    + (self.tips[i] - self.prev[i]) * sp.damp_mul
                    + ((target - self.tips[i]) * sp.stiffness + sp.grav) * self.dt2;
                self.prev[i] = self.tips[i];
                self.tips[i] =
                    head + (next - head).normalize_or((target - head).normalize_or(Vec3::Z)) * len;
                // Rotate about the existing head; loc, scale, rest and hierarchy stay intact.
                let local = Mat3::from_mat4(m)
                    .inverse()
                    .mul_vec3(self.tips[i] - head)
                    .normalize_or(Vec3::Z);
                let q = self.result.bones[i].quat() * Quat::from_rotation_arc(sp.rest_dir, local);
                self.result.bones[i].set_quat(q);
                gi = gp * self.result.pose_local(i);
            }
            self.globals[i] = gi;
        }
    }
}

/// Animated targets are always derived from the unmodified source, including IK.
pub fn spring_pose(scene: &Scene, id: ObjId, frame: f32) -> Result<Armature, String> {
    let (steps, dt) = schedule(scene, frame)?;
    let mut stepper = SpringStepper::new(scene, id, dt)?;
    let fps = scene.fps.clamp(1, 240) as f32;
    let start = scene.frame_start as f32;
    for step in 1..=steps {
        let f = (start + step as f32 * dt * fps).min(frame);
        stepper.step_at(f);
    }
    Ok(stepper.result)
}

const CLOTH_SUBSTEPS: usize = 4;
const CLOTH_ITERS_PER_SUBSTEP: usize = 2;

fn cloth_stretch_compliance(stiff: f32) -> f32 {
    let s = stiff.clamp(0.0, 1.0);
    if s >= 0.999 {
        0.0
    } else {
        let t = 1.0 - s;
        0.05 * t * t * t * t * t
    }
}

fn cloth_bend_compliance(bend: f32) -> f32 {
    let b = bend.clamp(0.0, 1.0);
    if b <= 1e-4 {
        f32::INFINITY
    } else if b >= 0.999 {
        1e-4
    } else {
        let t = 1.0 - b;
        0.5 * t * t * t * t + 1e-4
    }
}

struct ClothStepper {
    id: ObjId,
    is_static: bool,
    has_colliders: bool,
    ground: bool,
    posed: Scene,
    world: Mat4,
    local_verts: Vec<Vec3>,
    x: Vec<Vec3>,
    prev: Vec<Vec3>,
    vel: Vec<Vec3>,
    inv_mass: Vec<f32>,
    pinned_indices: Vec<usize>,
    unpinned_indices: Vec<usize>,
    pin_start_buf: Vec<Vec3>,
    pin_end_buf: Vec<Vec3>,
    dist_constraints: Vec<crate::xpbd::DistanceConstraint>,
    dist_lambdas: Vec<f32>,
    bend_constraints: Vec<crate::xpbd::BendingConstraint>,
    bend_lambdas: Vec<f32>,
    self_collision: bool,
    self_thickness: f32,
    excluded_pairs: Vec<(usize, usize)>,
    spatial_hash: crate::xpbd::SpatialHash,
    sub_dt: f32,
    sub_damp: f32,
    grav: Vec3,
    colliders: Vec<WorldCapsule>,
}

impl ClothStepper {
    fn new(scene: &Scene, id: ObjId, dt: f32) -> Result<Self, String> {
        let o = scene.get(id).ok_or("Missing cloth")?;
        let p = o.sim.cloth.as_ref().ok_or("Select cloth")?;
        let mesh = o.mesh().ok_or("Cloth requires a mesh")?;
        if o.skin.is_some() || o.sim.soft.is_some() || o.sim.fluid.is_some() {
            return Err("Cloth requires a separate unskinned mesh without soft body or fluid".into());
        }
        if mesh.verts.len() > MAX_VERTS {
            return Err("Cloth limit is 2000 vertices".into());
        }
        let is_static = scene_is_static(scene);
        let mut posed = scene.clone();
        posed.apply_animation(scene.frame_start as f32);
        let world = posed.world_matrix(id);
        if !world.is_finite() || world.determinant().abs() < 1e-8 {
            return Err("Cloth transform must be invertible".into());
        }
        let n = mesh.verts.len();
        let rest: Vec<Vec3> = mesh.verts.iter().map(|v| world.transform_point3(*v)).collect();
        let mut pinned = vec![false; n];
        for &idx in &p.pins {
            if idx < n {
                pinned[idx] = true;
            }
        }
        let mut pinned_indices = Vec::new();
        let mut unpinned_indices = Vec::with_capacity(n);
        let mut inv_mass = vec![1.0f32; n];
        for (i, &is_pin) in pinned.iter().enumerate() {
            if is_pin {
                pinned_indices.push(i);
                inv_mass[i] = 0.0;
            } else {
                unpinned_indices.push(i);
            }
        }

        // Structural + shear distance constraints.
        let mut raw_edges: Vec<(usize, usize)> = Vec::with_capacity(mesh.faces.len() * 6);
        for f in &mesh.faces {
            for i in 0..f.len() {
                for j in i + 1..f.len() {
                    let (a, b) = crate::mesh::ekey(f[i], f[j]);
                    if (b as usize) < n {
                        raw_edges.push((a as usize, b as usize));
                    }
                }
            }
        }
        raw_edges.sort_unstable();
        raw_edges.dedup();
        let stretch_alpha = cloth_stretch_compliance(unit(p.stiffness, 0.9));
        let mut dist_constraints = Vec::with_capacity(raw_edges.len());
        let mut edge_len_sum = 0.0f32;
        for &(a, b) in &raw_edges {
            let l = rest[a].distance(rest[b]);
            edge_len_sum += l;
            if pinned[a] && pinned[b] {
                continue;
            }
            dist_constraints.push(crate::xpbd::DistanceConstraint {
                a,
                b,
                rest_len: l,
                compliance: stretch_alpha,
            });
        }
        let mean_edge_len = if raw_edges.is_empty() {
            0.05
        } else {
            edge_len_sum / raw_edges.len() as f32
        };

        // Dihedral bending constraints from adjacent triangles sharing an interior edge.
        let bend_alpha = cloth_bend_compliance(unit(p.bending, 0.25));
        let mut bend_constraints = Vec::new();
        if bend_alpha.is_finite() {
            type EdgeTrisMap =
                std::collections::BTreeMap<(usize, usize), Vec<(usize, usize, usize)>>;
            let mut edge_tris: EdgeTrisMap = std::collections::BTreeMap::new();
            for f in &mesh.faces {
                if f.len() < 3 {
                    continue;
                }
                for k in 1..f.len() - 1 {
                    let tri = [f[0] as usize, f[k] as usize, f[k + 1] as usize];
                    if tri[0] >= n || tri[1] >= n || tri[2] >= n {
                        continue;
                    }
                    let edges = [
                        (tri[0], tri[1], tri[2]),
                        (tri[1], tri[2], tri[0]),
                        (tri[2], tri[0], tri[1]),
                    ];
                    for (u, v, opp) in edges {
                        let key = if u < v { (u, v) } else { (v, u) };
                        edge_tris.entry(key).or_default().push((u, v, opp));
                    }
                }
            }
            for (_key, tris) in edge_tris {
                if tris.len() == 2 {
                    let (u0, v0, opp0) = tris[0];
                    let (_, _, opp1) = tris[1];
                    if opp0 == opp1 {
                        continue;
                    }
                    if pinned[u0] && pinned[v0] && pinned[opp0] && pinned[opp1] {
                        continue;
                    }
                    if let Some(rest_angle) =
                        crate::xpbd::dihedral_angle(rest[u0], rest[v0], rest[opp0], rest[opp1])
                    {
                        bend_constraints.push(crate::xpbd::BendingConstraint {
                            p0: u0,
                            p1: v0,
                            p2: opp0,
                            p3: opp1,
                            rest_angle,
                            compliance: bend_alpha,
                        });
                    }
                }
            }
        }

        let self_collision = p.self_collision || (p.thickness.is_finite() && p.thickness > 1e-5);
        let self_thickness = if p.thickness.is_finite() && p.thickness > 1e-5 {
            p.thickness.clamp(1e-4, 2.0)
        } else {
            (mean_edge_len * 0.35).clamp(0.005, 0.25)
        };
        let excluded_pairs = if self_collision { raw_edges } else { Vec::new() };

        let has_colliders = posed.objects.iter().any(|obj| obj.sim.secondary_collider.is_some());
        let mut colliders = Vec::new();
        if has_colliders {
            collect_colliders(&posed, &mut colliders);
        }
        let sub_dt = dt / CLOTH_SUBSTEPS as f32;
        let damp = unit(p.damping, 0.1);
        let sub_damp = (1.0 - damp).powf(sub_dt * 60.0);
        let pin_n = pinned_indices.len();
        let dist_n = dist_constraints.len();
        let bend_n = bend_constraints.len();

        Ok(Self {
            id,
            is_static,
            has_colliders,
            ground: scene.physics_ground,
            posed,
            world,
            local_verts: mesh.verts.clone(),
            prev: rest.clone(),
            vel: vec![Vec3::ZERO; n],
            x: rest,
            inv_mass,
            pinned_indices,
            unpinned_indices,
            pin_start_buf: vec![Vec3::ZERO; pin_n],
            pin_end_buf: vec![Vec3::ZERO; pin_n],
            dist_constraints,
            dist_lambdas: vec![0.0; dist_n],
            bend_constraints,
            bend_lambdas: vec![0.0; bend_n],
            self_collision,
            self_thickness,
            excluded_pairs,
            spatial_hash: crate::xpbd::SpatialHash::default(),
            sub_dt,
            sub_damp,
            grav: scene.gravity * p.gravity.clamp(-10.0, 10.0),
            colliders,
        })
    }

    fn step_at(&mut self, eval_frame: f32) {
        if !self.is_static {
            self.posed.apply_animation(eval_frame);
            self.world = self.posed.world_matrix(self.id);
            if self.has_colliders {
                collect_colliders(&self.posed, &mut self.colliders);
            }
            let w = self.world;
            for (k, &i) in self.pinned_indices.iter().enumerate() {
                self.pin_start_buf[k] = self.x[i];
                self.pin_end_buf[k] = w.transform_point3(self.local_verts[i]);
            }
        }

        let sub_dt = self.sub_dt;
        let inv_sub_dt = 1.0 / sub_dt.max(1e-8);
        let sub_damp = self.sub_damp;
        let grav_dt = self.grav * sub_dt;
        let need_collide = self.has_colliders || self.ground;
        let has_bend = !self.bend_constraints.is_empty();

        for sub in 0..CLOTH_SUBSTEPS {
            // Update pinned vertices smoothly across substeps.
            if self.is_static {
                for &i in &self.pinned_indices {
                    self.prev[i] = self.x[i];
                }
            } else {
                let t = (sub + 1) as f32 / CLOTH_SUBSTEPS as f32;
                for (k, &i) in self.pinned_indices.iter().enumerate() {
                    self.prev[i] = self.x[i];
                    self.x[i] = if sub + 1 == CLOTH_SUBSTEPS {
                        self.pin_end_buf[k]
                    } else {
                        self.pin_start_buf[k].lerp(self.pin_end_buf[k], t)
                    };
                }
            }

            // Predict unpinned particles.
            for &i in &self.unpinned_indices {
                self.prev[i] = self.x[i];
                self.vel[i] = self.vel[i] * sub_damp + grav_dt;
                self.x[i] += self.vel[i] * sub_dt;
            }

            // Reset XPBD Lagrange multipliers for this substep.
            self.dist_lambdas.fill(0.0);
            if has_bend {
                self.bend_lambdas.fill(0.0);
            }

            for _ in 0..CLOTH_ITERS_PER_SUBSTEP {
                for (c, lam) in self.dist_constraints.iter().zip(&mut self.dist_lambdas) {
                    let (mut pa, mut pb) = (self.x[c.a], self.x[c.b]);
                    crate::xpbd::solve_distance_xpbd(
                        &mut pa,
                        &mut pb,
                        self.inv_mass[c.a],
                        self.inv_mass[c.b],
                        c.rest_len,
                        c.compliance,
                        sub_dt,
                        lam,
                    );
                    self.x[c.a] = pa;
                    self.x[c.b] = pb;
                }
                if has_bend {
                    for (c, lam) in self.bend_constraints.iter().zip(&mut self.bend_lambdas) {
                        let (mut p0, mut p1, mut p2, mut p3) =
                            (self.x[c.p0], self.x[c.p1], self.x[c.p2], self.x[c.p3]);
                        let w = [
                            self.inv_mass[c.p0],
                            self.inv_mass[c.p1],
                            self.inv_mass[c.p2],
                            self.inv_mass[c.p3],
                        ];
                        crate::xpbd::solve_bending_xpbd(
                            &mut p0,
                            &mut p1,
                            &mut p2,
                            &mut p3,
                            w,
                            c.rest_angle,
                            c.compliance,
                            sub_dt,
                            lam,
                        );
                        self.x[c.p0] = p0;
                        self.x[c.p1] = p1;
                        self.x[c.p2] = p2;
                        self.x[c.p3] = p3;
                    }
                }
                if self.self_collision {
                    self.spatial_hash.solve_self_collisions(
                        &mut self.x,
                        &self.inv_mass,
                        self.self_thickness,
                        &self.excluded_pairs,
                    );
                }
                if need_collide {
                    if self.has_colliders {
                        for &i in &self.unpinned_indices {
                            collide_capsules(&mut self.x[i], &self.colliders, self.ground);
                        }
                    } else {
                        for &i in &self.unpinned_indices {
                            if self.x[i].z < 0.0 {
                                self.x[i].z = 0.0;
                            }
                        }
                    }
                }
            }

            // Derive velocities from XPBD position deltas.
            for &i in &self.unpinned_indices {
                self.vel[i] = (self.x[i] - self.prev[i]) * inv_sub_dt;
            }
        }
    }

    fn local_verts_now(&self) -> Result<Vec<Vec3>, String> {
        let inv = self.world.inverse();
        if self.x.iter().any(|v| !v.is_finite()) {
            return Err("Nonfinite cloth result".into());
        }
        Ok(self.x.iter().map(|v| inv.transform_point3(*v)).collect())
    }
}

pub fn cloth_vertices(scene: &Scene, id: ObjId, frame: f32) -> Result<Vec<Vec3>, String> {
    let (steps, dt) = schedule(scene, frame)?;
    let mut stepper = ClothStepper::new(scene, id, dt)?;
    let fps = scene.fps.clamp(1, 240) as f32;
    let start = scene.frame_start as f32;
    for step in 1..=steps {
        let f = (start + step as f32 * dt * fps).min(frame);
        stepper.step_at(f);
    }
    stepper.local_verts_now()
}

/// Build all results before adding any copies. The source scene is never edited.
pub fn bake_copies(scene: &mut Scene) -> Result<Vec<ObjId>, String> {
    let count = scene.frame_end as i64 - scene.frame_start as i64 + 1;
    if !(1..=600).contains(&count) {
        return Err("Bake range must contain 1 to 600 frames".into());
    }
    let (_, dt) = schedule(scene, scene.frame_end as f32)?;
    let fps = scene.fps.clamp(1, 240) as f32;
    let start_f = scene.frame_start as f32;
    let mut copies = Vec::new();
    for o in &scene.objects {
        let spring = o
            .armature()
            .is_some_and(|a| a.bones.iter().any(|b| b.spring.is_some()));
        if !spring && o.sim.cloth.is_none() {
            continue;
        }
        let mut copy = o.clone();
        copy.name = format!("{} · Secondary Bake", o.name);
        if spring {
            let mut stepper = SpringStepper::new(scene, o.id, dt)?;
            let nbones = stepper.result.bones.len();
            let mut rot_curves: Vec<[FCurve; 3]> = (0..nbones)
                .map(|_| [FCurve::default(), FCurve::default(), FCurve::default()])
                .collect();
            let mut cur_step = 0usize;
            for f in scene.frame_start..=scene.frame_end {
                let ff = f as f32;
                let target_steps = schedule(scene, ff)?.0;
                if target_steps > cur_step {
                    for s in (cur_step + 1)..target_steps {
                        stepper.step_at(start_f + s as f32 * dt * fps);
                    }
                    let raw = start_f + target_steps as f32 * dt * fps;
                    if !stepper.is_static && raw > ff {
                        let saved_tips = stepper.tips.clone();
                        let saved_prev = stepper.prev.clone();
                        stepper.step_at(ff);
                        for (i, b) in stepper.result.bones.iter().enumerate() {
                            for axis in 0..3 {
                                rot_curves[i][axis].insert(ff, b.rot[axis], Interp::Linear);
                            }
                        }
                        stepper.tips = saved_tips;
                        stepper.prev = saved_prev;
                        stepper.step_at(raw);
                        cur_step = target_steps;
                        continue;
                    }
                    stepper.step_at(raw.min(ff));
                    cur_step = target_steps;
                }
                for (i, b) in stepper.result.bones.iter().enumerate() {
                    for axis in 0..3 {
                        rot_curves[i][axis].insert(ff, b.rot[axis], Interp::Linear);
                    }
                }
            }
            for (i, curves) in rot_curves.into_iter().enumerate() {
                for (axis, curve) in curves.into_iter().enumerate() {
                    copy.action
                        .curves
                        .insert(format!("bone.{i}.rotation.{axis}"), curve);
                }
            }
            for b in &mut copy.armature_mut().unwrap().bones {
                b.spring = None;
            }
            copy.armature_mut().unwrap().ik.clear();
        } else {
            let mut stepper = ClothStepper::new(scene, o.id, dt)?;
            let nverts = stepper.x.len();
            let mut data = Vec::with_capacity(count as usize * nverts * 3);
            let mut cur_step = 0usize;
            for f in scene.frame_start..=scene.frame_end {
                let ff = f as f32;
                let target_steps = schedule(scene, ff)?.0;
                if target_steps > cur_step {
                    for s in (cur_step + 1)..target_steps {
                        stepper.step_at(start_f + s as f32 * dt * fps);
                    }
                    let raw = start_f + target_steps as f32 * dt * fps;
                    if !stepper.is_static && raw > ff {
                        let saved_x = stepper.x.clone();
                        let saved_prev = stepper.prev.clone();
                        let saved_vel = stepper.vel.clone();
                        stepper.step_at(ff);
                        for v in stepper.local_verts_now()? {
                            data.extend_from_slice(&v.to_array());
                        }
                        stepper.x = saved_x;
                        stepper.prev = saved_prev;
                        stepper.vel = saved_vel;
                        stepper.step_at(raw);
                        cur_step = target_steps;
                        continue;
                    }
                    stepper.step_at(raw.min(ff));
                    cur_step = target_steps;
                }
                for v in stepper.local_verts_now()? {
                    data.extend_from_slice(&v.to_array());
                }
            }
            copy.sim.cloth = None;
            copy.sim.cache = Some(SimCache {
                kind: CacheKind::Verts,
                start: scene.frame_start,
                n: nverts as u32,
                size: 0.0,
                data: Arc::new(data),
            });
        }
        copies.push((o.id, copy));
    }
    if copies.is_empty() {
        return Err("No spring bones or cloth".into());
    }
    let mut ids = Vec::new();
    for (source, copy) in copies {
        let id = scene.add(copy);
        ids.push(id);
        let skins: Vec<_> = scene
            .objects
            .iter()
            .filter(|o| o.skin.as_ref().is_some_and(|s| s.armature == source))
            .cloned()
            .collect();
        for mut skin in skins {
            skin.name = format!("{} · Secondary Bake", skin.name);
            skin.skin.as_mut().unwrap().armature = id;
            ids.push(scene.add(skin));
        }
    }
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        mesh::{Mesh, MeshRef},
        rig::Bone,
        scene::{ObjKind, Object},
    };
    fn fixture() -> (Scene, ObjId, ObjId) {
        let mut s = Scene {
            frame_start: 3,
            frame_end: 15,
            ..Default::default()
        };
        let mesh = Mesh::new(
            vec![
                Vec3::new(-1.0, 0.0, 2.0),
                Vec3::new(1.0, 0.0, 2.0),
                Vec3::new(1.0, 0.0, 1.0),
                Vec3::new(-1.0, 0.0, 1.0),
            ],
            vec![vec![0, 1, 2, 3]],
        );
        let mut o = Object::new(0, "Cloth", ObjKind::Mesh(MeshRef::new(mesh)));
        o.sim.cloth = Some(Cloth {
            pins: vec![0, 1],
            ..Default::default()
        });
        let c = s.add(o);
        let mut a = Armature::new();
        a.bones[0].tail = Vec3::X;
        a.bones[0].spring = Some(Spring::default());
        let mut b = Bone::new("child", Vec3::X, Vec3::X * 2.0);
        b.parent = Some(0);
        b.spring = Some(Spring::default());
        a.bones.push(b);
        let mut o = Object::new(0, "Spring", ObjKind::Armature(a));
        o.location.z = 3.0;
        let r = s.add(o);
        (s, c, r)
    }
    #[test]
    fn replay_initial_interior_end_out_of_order_and_finite() {
        let (s, c, r) = fixture();
        let original = s.clone();
        for frame in [3.0, 9.0, 15.0, 6.5, 15.0, 3.0, 9.0] {
            let a = cloth_vertices(&s, c, frame).unwrap();
            let b = cloth_vertices(&s, c, frame).unwrap();
            assert_eq!(a, b);
            let mesh = s.get(c).unwrap().mesh().unwrap();
            assert_eq!(&a[..2], &mesh.verts[..2]);
            assert!(a.iter().all(|p| p.is_finite()));
            assert_eq!(s.evaluated(c, frame).unwrap().verts, a);
            assert_eq!(s.evaluated_mesh(c, frame).unwrap().verts, a);
            let arm = spring_pose(&s, r, frame).unwrap();
            assert_eq!(arm, spring_pose(&s, r, frame).unwrap());
            let ends = arm.posed_endpoints();
            assert!((ends[0].1 - ends[1].0).length() < 1e-5);
            for (h, t) in ends {
                assert!(h.is_finite() && t.is_finite());
                assert!((h.distance(t) - 1.0).abs() < 1e-4);
            }
        }
        assert_eq!(s, original);
        assert_eq!(
            cloth_vertices(&s, c, 3.0).unwrap(),
            s.get(c).unwrap().mesh().unwrap().verts
        );
    }
    #[test]
    fn spring_rest_and_long_run_stability() {
        let (mut s, _, r) = fixture();
        s.frame_end = 120;
        s.gravity = Vec3::ZERO;
        assert_eq!(
            spring_pose(&s, r, 120.0).unwrap().posed_endpoints(),
            s.get(r).unwrap().armature().unwrap().posed_endpoints()
        );
        s.gravity = Vec3::new(0.0, 0.0, -9.81);
        for f in [30.0, 60.0, 120.0] {
            for (h, t) in spring_pose(&s, r, f).unwrap().posed_endpoints() {
                assert!(t.is_finite());
                assert!((h.distance(t) - 1.0).abs() < 1e-4);
            }
        }
    }
    #[test]
    fn sphere_capsule_floor_and_pins() {
        let (mut s, c, _) = fixture();
        let mut obstacle = Object::new(0, "Collider", ObjKind::Empty);
        obstacle.sim.secondary_collider = Some(Capsule {
            a: Vec3::new(0.0, 0.0, 1.0),
            b: Vec3::new(0.0, 0.0, 1.0),
            radius: 1.0,
        });
        let id = s.add(obstacle);
        for capsule in [false, true] {
            if capsule {
                s.get_mut(id)
                    .unwrap()
                    .sim
                    .secondary_collider
                    .as_mut()
                    .unwrap()
                    .b
                    .z = 2.0;
            }
            let shape = s.get(id).unwrap().sim.secondary_collider.as_ref().unwrap();
            for frame in [6.0, 10.0, 15.0] {
                for p in cloth_vertices(&s, c, frame).unwrap().into_iter().skip(2) {
                    let ab = shape.b - shape.a;
                    let q = shape.a
                        + ab * ((p - shape.a).dot(ab) / ab.length_squared().max(1e-10))
                            .clamp(0.0, 1.0);
                    assert!(p.distance(q) >= shape.radius - 1e-5);
                    assert!(p.z >= 0.0);
                }
            }
        }
        let mut p = Vec3::new(10.0, 10.0, -5.0);
        collide(&mut p, &s);
        assert_eq!(p.z, 0.0);
        let mut p = s
            .get(id)
            .unwrap()
            .sim
            .secondary_collider
            .as_ref()
            .unwrap()
            .a;
        collide(&mut p, &s);
        assert!(p.is_finite());
    }
    #[test]
    fn bake_copies_source_equality_reopen_undo_and_sample_match() {
        let (mut s, c, r) = fixture();
        let before = s.clone();
        let mut h = crate::history::History::default();
        h.push(s.clone(), "Bake");
        let ids = bake_copies(&mut s).unwrap();
        assert_eq!(ids.len(), 2);
        assert_eq!(s.get(c), before.get(c));
        assert_eq!(s.get(r), before.get(r));
        let back = Scene::from_json(&s.to_json()).unwrap();
        assert_eq!(s, back);
        for f in [3.0, 8.0, 15.0] {
            assert_eq!(
                back.get(ids[0]).unwrap().soft_verts(f).unwrap(),
                cloth_vertices(&before, c, f).unwrap()
            );
            let mut posed = back.clone();
            posed.apply_animation(f);
            let a = posed.get(ids[1]).unwrap().armature().unwrap();
            let expected = spring_pose(&before, r, f).unwrap();
            for (actual, want) in a.posed_endpoints().iter().zip(expected.posed_endpoints()) {
                assert!(actual.1.distance(want.1) < 1e-4);
            }
        }
        assert_eq!(h.undo(&s).unwrap().0, before);
    }
    #[test]
    fn limits_and_old_defaults() {
        let (mut s, c, r) = fixture();
        s.frame_end = 100000;
        assert!(cloth_vertices(&s, c, 100000.0).is_err());
        assert!(spring_pose(&s, r, 100000.0).is_err());
        let before = s.clone();
        assert!(bake_copies(&mut s).is_err());
        assert_eq!(s, before);
        assert_eq!(
            serde_json::from_str::<Cloth>("{}").unwrap(),
            Cloth::default()
        );
        assert!(serde_json::from_str::<crate::sim::ObjSim>("{}")
            .unwrap()
            .cloth
            .is_none());
    }

    #[test]
    fn animated_cloth_bake_matches_single_frame_replay() {
        let (mut s, c, _) = fixture();
        {
            let obj = s.get_mut(c).unwrap();
            obj.location = Vec3::ZERO;
            obj.key_props(&crate::scene::KEY_LOC, 3.0, Interp::Linear);
            obj.location = Vec3::new(2.5, 0.0, 0.5);
            obj.key_props(&crate::scene::KEY_LOC, 15.0, Interp::Linear);
        }
        let before = s.clone();
        let ids = bake_copies(&mut s).unwrap();
        for f in [3.0, 4.0, 8.0, 12.0, 15.0] {
            assert_eq!(
                s.get(ids[0]).unwrap().soft_verts(f).unwrap(),
                cloth_vertices(&before, c, f).unwrap(),
                "mismatch at animated frame {f}"
            );
        }
    }

    #[test]
    fn xpbd_high_stiffness_cloth_stays_inextensible_at_60hz() {
        // Hanging 6x6 vertical cloth grid pinned along the top row, running at 60 fps.
        let cols = 6usize;
        let rows = 6usize;
        let mut verts = Vec::with_capacity(cols * rows);
        let mut faces = Vec::new();
        for r in 0..rows {
            for c in 0..cols {
                verts.push(Vec3::new(c as f32 * 0.2, 0.0, 3.0 - r as f32 * 0.2));
            }
        }
        for r in 0..rows - 1 {
            for c in 0..cols - 1 {
                let i = (r * cols + c) as u32;
                faces.push(vec![i, i + 1, i + cols as u32 + 1, i + cols as u32]);
            }
        }
        let pins: Vec<usize> = (0..cols).collect();
        let mesh = Mesh::new(verts.clone(), faces.clone());
        let mut scene = Scene { frame_start: 1, frame_end: 61, fps: 60, ..Default::default() };
        let mut o = Object::new(0, "Flag", ObjKind::Mesh(MeshRef::new(mesh)));
        o.sim.cloth = Some(Cloth {
            pins,
            stiffness: 1.0,
            damping: 0.15,
            gravity: 1.0,
            bending: 0.3,
            self_collision: true,
            thickness: 0.03,
        });
        let id = scene.add(o);
        let res = cloth_vertices(&scene, id, 61.0).unwrap();
        assert!(res.iter().all(|v| v.is_finite()), "cloth exploded");

        // Every structural edge must stay within < 2% of its rest length.
        let mut max_rel_err = 0.0f32;
        for f in &faces {
            for k in 0..f.len() {
                let a = f[k] as usize;
                let b = f[(k + 1) % f.len()] as usize;
                let l0 = verts[a].distance(verts[b]);
                let l1 = res[a].distance(res[b]);
                let rel = (l1 - l0).abs() / l0;
                max_rel_err = max_rel_err.max(rel);
            }
        }
        assert!(max_rel_err < 0.02, "stretch error exceeded 2%: {max_rel_err:.4}");
    }

    #[test]
    fn xpbd_dihedral_bending_resists_cantilever_droop() {
        // Horizontal cloth strip pinned on one end: stiff bending droops less than zero bending.
        let run_strip = |bending: f32| -> f32 {
            let mut verts = Vec::new();
            let mut faces = Vec::new();
            for c in 0..5 {
                verts.push(Vec3::new(c as f32 * 0.25, -0.15, 2.0));
                verts.push(Vec3::new(c as f32 * 0.25, 0.15, 2.0));
            }
            for c in 0..4 {
                let i = (c * 2) as u32;
                faces.push(vec![i, i + 2, i + 3, i + 1]);
            }
            let mut s = Scene { frame_start: 1, frame_end: 20, fps: 60, ..Default::default() };
            let mut o = Object::new(0, "Strip", ObjKind::Mesh(MeshRef::new(Mesh::new(verts, faces))));
            o.sim.cloth = Some(Cloth {
                pins: vec![0, 1, 2, 3],
                stiffness: 0.95,
                damping: 0.2,
                gravity: 1.0,
                bending,
                ..Default::default()
            });
            let id = s.add(o);
            let out = cloth_vertices(&s, id, 20.0).unwrap();
            (out[8].z + out[9].z) * 0.5
        };
        let z_soft = run_strip(0.0);
        let z_stiff = run_strip(0.95);
        assert!(z_stiff > z_soft + 0.02, "bending did not resist droop: stiff={z_stiff} vs soft={z_soft}");
    }
}
