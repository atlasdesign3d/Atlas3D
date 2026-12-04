//! Extra simulation data on objects (joints, force fields, soft bodies,
//! fluids) and the "Bake" that turns all of it into timeline data.
//!
//! Rigid bodies (and joints) bake to keyframes, as before. Soft bodies bake
//! the vertex positions of every frame and fluids bake the particle positions
//! of every frame into a cache stored in the object, so playing and
//! rendering reproduce the simulation exactly without running it again.

use crate::fluid::{Fluid, FluidEnv, FluidSim};
use crate::forces::{self, ForceField};
use crate::joints::Joint;
use crate::physics::{self, BodyKind, Collider};
use crate::scene::{ObjId, ObjKind, Object, Scene};
use crate::softbody::{self, SoftBody, SoftSim};
use glam::{Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// A rigid collider that soft bodies and fluids bump into.
#[derive(Clone, Copy, Debug)]
pub struct Obstacle {
    pub pos: Vec3,
    pub quat: Quat,
    pub collider: Collider,
}

/// Everything the simulation can attach to an object. Empty by default, so
/// old files and plain objects carry nothing.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ObjSim {
    pub cloth: Option<crate::secondary::Cloth>,
    pub secondary_collider: Option<crate::secondary::Capsule>,
    /// On an Empty: connects two rigid bodies.
    pub joint: Option<Joint>,
    /// On an Empty: pushes everything around it.
    pub field: Option<ForceField>,
    /// On a mesh: squashes and bounces back.
    pub soft: Option<SoftBody>,
    /// On a mesh: its volume is filled with fluid particles.
    pub fluid: Option<Fluid>,
    /// Baked soft-body or fluid motion.
    pub cache: Option<SimCache>,
}

impl ObjSim {
    pub fn is_empty(&self) -> bool {
        *self == ObjSim::default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CacheKind {
    /// Local-space vertex positions of the mesh.
    Verts,
    /// World-space fluid particle positions.
    Points,
}

/// Baked positions: `n` points per frame, frames starting at `start`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SimCache {
    pub kind: CacheKind,
    pub start: i32,
    pub n: u32,
    /// Distance between fluid particles (for meshing and drawing).
    pub size: f32,
    pub data: Arc<Vec<f32>>,
}

impl PartialEq for SimCache {
    fn eq(&self, o: &Self) -> bool {
        self.kind == o.kind && self.start == o.start && self.n == o.n && self.size == o.size && (Arc::ptr_eq(&self.data, &o.data) || self.data == o.data)
    }
}

impl SimCache {
    pub fn frames(&self) -> usize {
        if self.n == 0 {
            0
        } else {
            self.data.len() / (self.n as usize * 3)
        }
    }

    /// The positions for `frame` (the first / last baked frame outside the range).
    pub fn at(&self, frame: f32) -> Option<&[f32]> {
        let frames = self.frames();
        if frames == 0 {
            return None;
        }
        let i = (frame.round() as i32 - self.start).clamp(0, frames as i32 - 1) as usize;
        let len = self.n as usize * 3;
        self.data.get(i * len..(i + 1) * len)
    }
}

fn vec3s(s: &[f32]) -> Vec<Vec3> {
    s.as_chunks::<3>().0.iter().map(|c| Vec3::from_array(*c)).collect()
}

impl Object {
    /// Baked soft-body vertices for `frame` (local space), if they still
    /// match the mesh.
    pub fn soft_verts(&self, frame: f32) -> Option<Vec<Vec3>> {
        let c = self.sim.cache.as_ref().filter(|c| c.kind == CacheKind::Verts)?;
        if self.mesh()?.verts.len() != c.n as usize {
            return None;
        }
        Some(vec3s(c.at(frame)?))
    }

    /// True when the mesh is drawn from baked soft-body vertices.
    pub fn has_vertex_cache(&self) -> bool {
        self.sim.cache.as_ref().is_some_and(|c| c.kind == CacheKind::Verts)
    }

    /// Baked fluid particles for `frame` (world space).
    pub fn fluid_points(&self, frame: f32) -> Option<Vec<Vec3>> {
        let c = self.sim.cache.as_ref().filter(|c| c.kind == CacheKind::Points)?;
        Some(vec3s(c.at(frame)?))
    }
}

/// Rigid colliders as they are posed on a given frame.
pub struct ObstacleSet {
    items: Vec<(ObjId, Collider, Vec3, Vec3)>,
}

impl ObstacleSet {
    pub fn new(scene: &Scene) -> Self {
        let mut items = Vec::new();
        for o in scene.objects.iter().filter(|o| o.visible && matches!(o.physics, BodyKind::Active | BodyKind::Passive)) {
            if o.sim.soft.is_some() || o.sim.fluid.is_some() {
                continue;
            }
            let Some(mesh) = o.mesh() else { continue };
            let (_, _, scale) = (0, 0, scene.world_matrix(o.id).to_scale_rotation_translation().0);
            let (collider, center) = physics::collider_for(mesh, scale);
            items.push((o.id, collider, center, scale));
        }
        Self { items }
    }

    pub fn at(&self, posed: &Scene) -> Vec<Obstacle> {
        self.items
            .iter()
            .map(|(id, collider, center, scale)| {
                let (_, quat, origin) = posed.world_matrix(*id).to_scale_rotation_translation();
                Obstacle { pos: origin + quat * (*scale * *center), quat, collider: *collider }
            })
            .collect()
    }
}

impl Scene {
    /// True when there is anything to bake: rigid bodies, soft bodies or fluids.
    pub fn has_bakeable(&self) -> bool {
        self.objects.iter().any(|o| o.mesh().is_some() && (o.physics == BodyKind::Active || o.sim.soft.is_some() || o.sim.fluid.is_some()))
    }

    /// Forget every baked soft-body and fluid cache. Returns how many there were.
    pub fn clear_sim_caches(&mut self) -> usize {
        let mut n = 0;
        for o in &mut self.objects {
            if o.sim.cache.take().is_some() {
                n += 1;
            }
        }
        n
    }
}

/// What a bake produced.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Baked {
    pub rigid: usize,
    pub soft: usize,
    pub fluid: usize,
}

impl Baked {
    pub fn total(&self) -> usize {
        self.rigid + self.soft + self.fluid
    }
}

const SOFT_SUBSTEPS: u32 = 4;
const FLUID_SUBSTEPS: u32 = 2;

fn round3(v: Vec3) -> [f32; 3] {
    let r = |x: f32| (x * 1000.0).round() / 1000.0;
    [r(v.x), r(v.y), r(v.z)]
}

/// Bake all physics from `start` to `end`: rigid bodies and joints (to
/// keyframes), then soft bodies and fluids (to caches). Force fields act on
/// all of them.
pub fn bake_all(scene: &mut Scene, start: i32, end: i32) -> Result<Baked, String> {
    let mut out = Baked { rigid: physics::bake_to_keys(scene, start, end).unwrap_or(0), ..Baked::default() };
    let fps = scene.fps.max(1) as f32;
    let mut posed = scene.clone();
    posed.apply_animation(start as f32);
    let obstacles = ObstacleSet::new(&posed);

    struct SoftJob {
        id: ObjId,
        sim: SoftSim,
        params: SoftBody,
        inv: Mat4,
        bounce: f32,
        friction: f32,
        frames: Vec<f32>,
    }
    struct FluidJob {
        id: ObjId,
        sim: FluidSim,
        frames: Vec<f32>,
    }
    let mut softs: Vec<SoftJob> = Vec::new();
    let mut fluids: Vec<FluidJob> = Vec::new();
    let nframes = (end - start + 1).max(0) as usize;
    for o in posed.objects.iter().filter(|o| o.visible) {
        let Some(mesh) = o.mesh() else { continue };
        let world = posed.world_matrix(o.id);
        if let Some(sb) = &o.sim.soft {
            if mesh.verts.len() > softbody::MAX_VERTS {
                return Err(format!("{} has too many vertices for a soft body (max {})", o.name, softbody::MAX_VERTS));
            }
            let pts: Vec<Vec3> = mesh.verts.iter().map(|v| world.transform_point3(*v)).collect();
            let cap = nframes.saturating_mul(pts.len()).saturating_mul(3);
            softs.push(SoftJob {
                id: o.id,
                sim: SoftSim::new(pts, &mesh.faces),
                params: sb.clone(),
                inv: world.inverse(),
                bounce: o.bounciness.clamp(0.0, 1.0),
                friction: o.friction.clamp(0.0, 1.0),
                frames: Vec::with_capacity(cap),
            });
        } else if let Some(fl) = &o.sim.fluid {
            let (scale, quat, origin) = world.to_scale_rotation_translation();
            let (collider, center) = physics::collider_for(mesh, scale);
            let pos = origin + quat * (scale * center);
            let floor = if scene.physics_ground {
                0.0
            } else {
                pos.z
                    - match collider {
                        Collider::Sphere { r } => r,
                        Collider::Box { half } => half.z,
                    }
            };
            let sim = FluidSim::new(fl, pos, quat, collider, floor);
            let cap = nframes.saturating_mul(sim.x.len()).saturating_mul(3);
            fluids.push(FluidJob { id: o.id, sim, frames: Vec::with_capacity(cap) });
        }
    }
    if out.rigid == 0 && softs.is_empty() && fluids.is_empty() {
        return Err("nothing to bake".into());
    }
    if !softs.is_empty() || !fluids.is_empty() {
        let has_fields = posed.objects.iter().any(|o| o.sim.field.is_some());
        let has_obstacles = !obstacles.items.is_empty();
        for f in start..=end {
            if f > start {
                if has_obstacles || has_fields {
                    posed.apply_animation(f as f32);
                }
                let obs = if has_obstacles { obstacles.at(&posed) } else { Vec::new() };
                let fields = if has_fields { forces::sources(&posed) } else { Vec::new() };
                let t0 = (f - 1 - start) as f32 / fps;
                for job in &mut softs {
                    let dt = 1.0 / (fps * SOFT_SUBSTEPS as f32);
                    for s in 0..SOFT_SUBSTEPS {
                        let env = softbody::Env {
                            gravity: scene.gravity,
                            ground: scene.physics_ground,
                            obstacles: &obs,
                            fields: &fields,
                            time: t0 + s as f32 * dt,
                            bounce: job.bounce,
                            friction: job.friction,
                        };
                        job.sim.step(&job.params, &env, dt);
                    }
                }
                for job in &mut fluids {
                    let dt = 1.0 / (fps * FLUID_SUBSTEPS as f32);
                    for s in 0..FLUID_SUBSTEPS {
                        let env = FluidEnv { gravity: scene.gravity, ground: scene.physics_ground, obstacles: &obs, fields: &fields, time: t0 + s as f32 * dt };
                        job.sim.step(&env, dt);
                    }
                }
            }
            for job in &mut softs {
                job.frames.extend(job.sim.x.iter().flat_map(|p| round3(job.inv.transform_point3(*p))));
            }
            for job in &mut fluids {
                job.frames.extend(job.sim.x.iter().flat_map(|p| round3(*p)));
            }
        }
    }
    for job in softs {
        if let Some(o) = scene.get_mut(job.id) {
            o.sim.cache = Some(SimCache { kind: CacheKind::Verts, start, n: job.sim.x.len() as u32, size: 0.0, data: Arc::new(job.frames) });
            out.soft += 1;
        }
    }
    for job in fluids {
        if let Some(o) = scene.get_mut(job.id) {
            o.sim.cache = Some(SimCache { kind: CacheKind::Points, start, n: job.sim.x.len() as u32, size: job.sim.spacing, data: Arc::new(job.frames) });
            out.fluid += 1;
        }
    }
    Ok(out)
}

/// New mesh objects made from a baked fluid at `frame`: its surface, or
/// droplets (one tiny shape per particle). Returns the mesh in world space.
pub fn fluid_mesh(o: &Object, frame: f32, droplets: bool) -> Option<crate::mesh::Mesh> {
    let pts = o.fluid_points(frame)?;
    let size = o.sim.cache.as_ref()?.size.max(0.01);
    Some(if droplets { crate::fluid::droplets(&pts, size * 0.4) } else { crate::fluid::surface_mesh(&pts, size) })
}

/// True for objects that carry any simulation data worth listing.
pub fn is_sim_empty(o: &Object) -> bool {
    matches!(o.kind, ObjKind::Empty) && o.sim.joint.is_none() && o.sim.field.is_none()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forces::FieldKind;
    use crate::joints::JointKind;
    use crate::mesh::MeshRef;
    use crate::primitives;

    fn mesh_obj(scene: &mut Scene, name: &str, mesh: crate::mesh::Mesh, loc: Vec3) -> ObjId {
        let mut o = Object::new(0, name, ObjKind::Mesh(MeshRef::new(mesh)));
        o.location = loc;
        scene.add(o)
    }

    fn short_scene() -> Scene {
        Scene { frame_start: 1, frame_end: 24, ..Scene::default() }
    }

    #[test]
    fn soft_body_bakes_a_vertex_cache() {
        let mut s = short_scene();
        let id = mesh_obj(&mut s, "Jelly", primitives::cube(2.0), Vec3::new(0.0, 0.0, 3.0));
        s.get_mut(id).unwrap().sim.soft = Some(SoftBody::default());
        let r = bake_all(&mut s, 1, 24).unwrap();
        assert_eq!(r, Baked { rigid: 0, soft: 1, fluid: 0 });
        let o = s.get(id).unwrap();
        let c = o.sim.cache.as_ref().unwrap();
        assert_eq!(c.frames(), 24);
        assert!(o.has_vertex_cache());
        // It falls: the cube's lowest vertex (local z -1 at the start) moves in world space.
        let first = o.soft_verts(1.0).unwrap();
        let last = o.soft_verts(24.0).unwrap();
        assert_eq!(first.len(), 8);
        assert!(last.iter().map(|v| v.z).sum::<f32>() < first.iter().map(|v| v.z).sum::<f32>() - 1.0);
        // The evaluated mesh follows the cache.
        let m = o.evaluated_mesh(24.0).unwrap();
        assert_eq!(m.verts[0], last[0]);
        // Rebaking gives the same result.
        let again = {
            let mut s2 = s.clone();
            bake_all(&mut s2, 1, 24).unwrap();
            s2.get(id).unwrap().sim.cache.clone()
        };
        assert_eq!(again, s.get(id).unwrap().sim.cache);
    }

    #[test]
    fn fluid_bakes_particles_and_converts() {
        let mut s = short_scene();
        let id = mesh_obj(&mut s, "Water", primitives::cube(1.5), Vec3::new(0.0, 0.0, 2.0));
        s.get_mut(id).unwrap().sim.fluid = Some(Fluid { quality: crate::fluid::Quality::Low, ..Fluid::default() });
        let r = bake_all(&mut s, 1, 12).unwrap();
        assert_eq!(r.fluid, 1);
        let o = s.get(id).unwrap();
        let (a, b) = (o.fluid_points(1.0).unwrap(), o.fluid_points(12.0).unwrap());
        assert_eq!(a.len(), b.len());
        assert!(b.iter().map(|p| p.z).sum::<f32>() < a.iter().map(|p| p.z).sum::<f32>(), "it must fall");
        assert!(fluid_mesh(o, 12.0, false).unwrap().faces.len() > 20);
        assert_eq!(fluid_mesh(o, 12.0, true).unwrap().verts.len(), a.len() * 6);
    }

    #[test]
    fn wind_moves_a_soft_body_sideways() {
        let mut s = short_scene();
        let id = mesh_obj(&mut s, "Jelly", primitives::cube(1.0), Vec3::new(0.0, 0.0, 6.0));
        s.get_mut(id).unwrap().sim.soft = Some(SoftBody::default());
        let mut wind = Object::new(0, "Wind", ObjKind::Empty);
        let mut f = ForceField::new(FieldKind::Wind);
        f.strength = 6.0;
        wind.sim.field = Some(f);
        // Aim the field's Z axis along +X.
        wind.rotation = Vec3::new(0.0, 90.0, 0.0);
        s.add(wind);
        bake_all(&mut s, 1, 20).unwrap();
        let o = s.get(id).unwrap();
        let end = o.soft_verts(20.0).unwrap();
        let dx = end.iter().map(|v| v.x).sum::<f32>() / end.len() as f32;
        assert!(dx > 0.5, "wind did not push it: {dx}");
    }

    #[test]
    fn rigid_bake_uses_joints_and_fields() {
        let mut s = short_scene();
        let id = mesh_obj(&mut s, "Box", primitives::cube(1.0), Vec3::new(2.0, 0.0, 5.0));
        s.get_mut(id).unwrap().physics = BodyKind::Active;
        let mut hinge = Object::new(0, "Hinge", ObjKind::Empty);
        hinge.location = Vec3::new(0.0, 0.0, 5.0);
        // Hinge axis (Z) rotated to Y.
        hinge.rotation = Vec3::new(90.0, 0.0, 0.0);
        let mut j = crate::joints::Joint::new(JointKind::Hinge);
        j.b = Some(id);
        hinge.sim.joint = Some(j);
        s.add(hinge);
        let r = bake_all(&mut s, 1, 24).unwrap();
        assert_eq!(r.rigid, 1);
        let o = s.get(id).unwrap();
        let z = o.action.curves["location.2"].keys.last().unwrap().value;
        let x = o.action.curves["location.0"].keys.last().unwrap().value;
        // Swung on the hinge: still about 2 m from the pivot, and it dropped less than a free fall.
        let d = Vec3::new(x, 0.0, z - 5.0).length();
        assert!((d - 2.0).abs() < 0.3, "distance from pivot {d}");
        assert!(z > 5.0 - 0.5 * 9.81 * 1.0, "free fall would reach {}", 5.0 - 0.5 * 9.81);
    }

    #[test]
    fn nothing_to_bake_is_an_error() {
        let mut s = short_scene();
        assert!(bake_all(&mut s, 1, 5).is_err());
        assert!(!s.has_bakeable());
    }

    #[test]
    fn old_files_have_no_sim_data() {
        let json = r#"{"id":1,"name":"Cube","kind":"Empty","location":[0,0,0],"rotation":[0,0,0],"scale":[1,1,1]}"#;
        let o: Object = serde_json::from_str(json).unwrap();
        assert!(o.sim.is_empty());
    }

    #[test]
    fn sim_data_survives_a_save() {
        let mut s = short_scene();
        let id = mesh_obj(&mut s, "Jelly", primitives::cube(1.0), Vec3::new(0.0, 0.0, 2.0));
        s.get_mut(id).unwrap().sim.soft = Some(SoftBody::default());
        bake_all(&mut s, 1, 6).unwrap();
        let back = Scene::from_json(&s.to_json()).unwrap();
        assert_eq!(back.get(id).unwrap().sim, s.get(id).unwrap().sim);
        assert_eq!(s.clear_sim_caches(), 1);
        assert!(s.get(id).unwrap().sim.cache.is_none());
    }
}
