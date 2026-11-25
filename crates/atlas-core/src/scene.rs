//! Scene data: objects, materials, lights, cameras, world and render settings.
//! Everything here is plain data saved as JSON (`.atlas` files).

use crate::anim::{Action, Interp};
use crate::audio::AudioClip;
use crate::mesh::{Mesh, MeshRef};
use crate::video::VideoSource;
use crate::modifiers::{self, Modifier};
use crate::particles::Emitter;
use crate::physics::BodyKind;
use glam::{EulerRot, Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};

pub type ObjId = u64;

pub const FILE_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LightKind {
    Point,
    Sun,
    Spot,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Light {
    pub kind: LightKind,
    pub color: [f32; 3],
    /// Point/spot: watts-like strength. Sun: intensity.
    pub power: f32,
    pub spot_angle: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Camera {
    pub fov_deg: f32,
    pub near: f32,
    pub far: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ObjKind {
    Mesh(MeshRef),
    Light(Light),
    Camera(Camera),
    Empty,
    Emitter(Box<Emitter>),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Material {
    pub base_color: [f32; 4],
    pub metallic: f32,
    pub roughness: f32,
    pub emission: f32,
    #[serde(default)]
    pub toon: bool,
    /// Image textures (multiplied with the values above).
    #[serde(default)]
    pub base_tex: crate::texture::TextureSlot,
    #[serde(default)]
    pub normal_tex: crate::texture::TextureSlot,
    #[serde(default)]
    pub emit_tex: crate::texture::TextureSlot,
}

impl Default for Material {
    fn default() -> Self {
        Self {
            base_color: [0.8, 0.8, 0.8, 1.0],
            metallic: 0.0,
            roughness: 0.5,
            emission: 0.0,
            toon: false,
            base_tex: Default::default(),
            normal_tex: Default::default(),
            emit_tex: Default::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Object {
    pub id: ObjId,
    pub name: String,
    pub kind: ObjKind,
    pub location: Vec3,
    /// Euler XYZ in degrees (Blender's default rotation mode).
    pub rotation: Vec3,
    pub scale: Vec3,
    #[serde(default)]
    pub parent: Option<ObjId>,
    #[serde(default)]
    pub material: Material,
    #[serde(default)]
    pub modifiers: Vec<Modifier>,
    #[serde(default)]
    pub reduction: f32,
    #[serde(default)]
    pub action: Action,
    #[serde(default = "yes")]
    pub visible: bool,
    #[serde(default = "yes")]
    pub render: bool,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub collection: String,
    /// Video/image shown on this object (textured plane), if any.
    #[serde(default)]
    pub video: Option<VideoSource>,
    /// Rigid-body role in the physics simulation.
    #[serde(default)]
    pub physics: BodyKind,
    #[serde(default = "default_mass")]
    pub mass: f32,
    /// Bounciness 0–1 (restitution).
    #[serde(default = "default_bounce")]
    pub bounciness: f32,
    #[serde(default = "default_friction")]
    pub friction: f32,
}

fn yes() -> bool {
    true
}

fn default_mass() -> f32 {
    1.0
}

fn default_bounce() -> f32 {
    0.4
}

fn default_friction() -> f32 {
    0.5
}

fn default_gravity() -> Vec3 {
    Vec3::new(0.0, 0.0, -9.81)
}

impl Object {
    pub fn new(id: ObjId, name: impl Into<String>, kind: ObjKind) -> Self {
        Self {
            id,
            name: name.into(),
            kind,
            location: Vec3::ZERO,
            rotation: Vec3::ZERO,
            scale: Vec3::ONE,
            parent: None,
            material: Material::default(),
            modifiers: Vec::new(),
            reduction: 0.0,
            action: Action::default(),
            visible: true,
            render: true,
            locked: false,
            collection: String::new(),
            video: None,
            physics: BodyKind::None,
            mass: 1.0,
            bounciness: 0.4,
            friction: 0.5,
        }
    }

    pub fn mesh(&self) -> Option<&Mesh> {
        match &self.kind {
            ObjKind::Mesh(m) => Some(m.get()),
            _ => None,
        }
    }

    pub fn mesh_mut(&mut self) -> Option<&mut Mesh> {
        match &mut self.kind {
            ObjKind::Mesh(m) => Some(m.make_mut()),
            _ => None,
        }
    }

    pub fn quat(&self) -> Quat {
        let r = self.rotation * (std::f32::consts::PI / 180.0);
        Quat::from_euler(EulerRot::ZYX, r.z, r.y, r.x)
    }

    pub fn set_quat(&mut self, q: Quat) {
        let (z, y, x) = q.to_euler(EulerRot::ZYX);
        self.rotation = Vec3::new(x, y, z) * (180.0 / std::f32::consts::PI);
    }

    pub fn local_matrix(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale, self.quat(), self.location)
    }

    pub fn set_local_matrix(&mut self, m: Mat4) {
        let (s, r, t) = m.to_scale_rotation_translation();
        self.scale = s;
        self.location = t;
        // Keep the euler close to the previous one to avoid 180° flips.
        let prev = self.rotation;
        self.set_quat(r);
        for i in 0..3 {
            while self.rotation[i] - prev[i] > 180.0 {
                self.rotation[i] -= 360.0;
            }
            while prev[i] - self.rotation[i] > 180.0 {
                self.rotation[i] += 360.0;
            }
        }
    }

    pub fn kind_name(&self) -> &'static str {
        match &self.kind {
            ObjKind::Mesh(_) => "Mesh",
            ObjKind::Light(l) => match l.kind {
                LightKind::Point => "Point Light",
                LightKind::Sun => "Sun",
                LightKind::Spot => "Spot Light",
            },
            ObjKind::Camera(_) => "Camera",
            ObjKind::Empty => "Empty",
            ObjKind::Emitter(_) => "Emitter",
        }
    }

    pub fn icon(&self) -> &'static str {
        match &self.kind {
            ObjKind::Mesh(_) => "▲",
            ObjKind::Light(_) => "💡",
            ObjKind::Camera(_) => "🎥",
            ObjKind::Empty => "✚",
            ObjKind::Emitter(_) => "◎",
        }
    }

    /// Mesh after the modifier stack.
    pub fn evaluated_mesh(&self, frame: f32) -> Option<Mesh> {
        self.mesh().map(|m| modifiers::evaluate(&crate::decimate::decimate(m, 1.0 - self.reduction.clamp(0.0, 0.95)), &self.modifiers, frame))
    }

    // ---- Animation: property paths --------------------------------------

    pub fn get_prop(&self, path: &str) -> Option<f32> {
        let (name, idx) = path.split_once('.').unwrap_or((path, "0"));
        let i: usize = idx.parse().ok()?;
        Some(match name {
            "location" => self.location[i],
            "rotation" => self.rotation[i],
            "scale" => self.scale[i],
            "color" => self.material.base_color[i],
            "emission" => self.material.emission,
            "power" => match &self.kind {
                ObjKind::Light(l) => l.power,
                _ => return None,
            },
            "fov" => match &self.kind {
                ObjKind::Camera(c) => c.fov_deg,
                _ => return None,
            },
            _ => return None,
        })
    }

    pub fn set_prop(&mut self, path: &str, v: f32) {
        let (name, idx) = path.split_once('.').unwrap_or((path, "0"));
        let Ok(i) = idx.parse::<usize>() else { return };
        match name {
            "location" if i < 3 => self.location[i] = v,
            "rotation" if i < 3 => self.rotation[i] = v,
            "scale" if i < 3 => self.scale[i] = v,
            "color" if i < 4 => self.material.base_color[i] = v,
            "emission" => self.material.emission = v,
            "power" => {
                if let ObjKind::Light(l) = &mut self.kind {
                    l.power = v
                }
            }
            "fov" => {
                if let ObjKind::Camera(c) = &mut self.kind {
                    c.fov_deg = v
                }
            }
            _ => {}
        }
    }

    /// Insert keys for the given properties at `frame` (Blender's "I").
    pub fn key_props(&mut self, props: &[&str], frame: f32, interp: Interp) {
        for p in props {
            if let Some(v) = self.get_prop(p) {
                self.action.curves.entry(p.to_string()).or_default().insert(frame, v, interp);
            }
        }
    }

    pub fn apply_animation(&mut self, frame: f32) {
        let values: Vec<(String, f32)> = self
            .action
            .curves
            .iter()
            .filter_map(|(p, c)| c.eval(frame).map(|v| (p.clone(), v)))
            .collect();
        for (p, v) in values {
            self.set_prop(&p, v);
        }
    }
}

pub const KEY_LOC: [&str; 3] = ["location.0", "location.1", "location.2"];
pub const KEY_ROT: [&str; 3] = ["rotation.0", "rotation.1", "rotation.2"];
pub const KEY_SCALE: [&str; 3] = ["scale.0", "scale.1", "scale.2"];
pub const KEY_COLOR: [&str; 4] = ["color.0", "color.1", "color.2", "color.3"];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct World {
    pub color: [f32; 3],
    pub ambient: f32,
    /// Built-in sun used in Solid view and when the scene has no lights.
    pub default_light: bool,
}

impl Default for World {
    fn default() -> Self {
        Self { color: [0.05, 0.05, 0.06], ambient: 0.25, default_light: true }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RenderSettings {
    pub width: u32,
    pub height: u32,
    /// Supersampling factor for smoother edges (1–4).
    pub samples: u32,
    pub transparent: bool,
}

impl Default for RenderSettings {
    fn default() -> Self {
        Self { width: 1920, height: 1080, samples: 2, transparent: false }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Scene {
    #[serde(default)]
    pub version: u32,
    pub objects: Vec<Object>,
    pub next_id: ObjId,
    pub frame_start: i32,
    pub frame_end: i32,
    pub fps: u32,
    pub active_camera: Option<ObjId>,
    /// Sounds that play with the timeline (each: file, start frame, volume).
    #[serde(default)]
    pub sounds: Vec<AudioClip>,
    #[serde(default)]
    pub world: World,
    #[serde(default)]
    pub render: RenderSettings,
    #[serde(default)]
    pub cursor: Vec3,
    /// Gravity used by the physics bake (metres per second squared, Z-up).
    #[serde(default = "default_gravity")]
    pub gravity: Vec3,
    /// Collide with the z = 0 ground plane when baking physics.
    #[serde(default = "yes")]
    pub physics_ground: bool,
}

impl Default for Scene {
    fn default() -> Self {
        Self {
            version: FILE_VERSION,
            objects: Vec::new(),
            next_id: 1,
            frame_start: 1,
            frame_end: 120,
            fps: 24,
            active_camera: None,
            sounds: Vec::new(),
            world: World::default(),
            render: RenderSettings::default(),
            cursor: Vec3::ZERO,
            gravity: default_gravity(),
            physics_ground: true,
        }
    }
}

impl Scene {
    /// Resolve targets in the owner's local space, including their stack.
    /// Cycles and excessively deep dependency chains leave that modifier inert.
    pub fn modifier_target(&self, owner: ObjId, target: ObjId, frame: f32) -> Option<Mesh> {
        self.resolve_modifier_target(owner, target, frame, &[owner])
    }

    fn resolve_modifier_target(&self, owner: ObjId, target: ObjId, frame: f32, path: &[ObjId]) -> Option<Mesh> {
        if path.contains(&target) || path.len() >= 32 { return None; }
        let inv = self.world_matrix(owner).inverse();
        if !inv.is_finite() { return None; }
        let o = self.get(target)?;
        let mut m = self.evaluate_stack(target, &o.modifiers, frame, path)?;
        m.transform(inv * self.world_matrix(target));
        Some(m)
    }

    fn evaluate_stack(&self, id: ObjId, mods: &[Modifier], frame: f32, path: &[ObjId]) -> Option<Mesh> {
        let o = self.get(id)?;
        let base = crate::decimate::decimate(o.mesh()?, 1.0 - o.reduction.clamp(0.0, 0.95));
        let mut path = path.to_vec();
        path.push(id);
        Some(modifiers::evaluate_with(&base, mods, frame,
            &|target| self.resolve_modifier_target(id, target, frame, &path),
            &|target| self.resolve_modifier_target(id, target, frame, &path).map(|m| m.verts)))
    }

    pub fn evaluate_modifiers(&self, id: ObjId, mods: &[Modifier], frame: f32) -> Option<Mesh> {
        self.evaluate_stack(id, mods, frame, &[])
    }

    pub fn evaluated_mesh(&self, id: ObjId, frame: f32) -> Option<Mesh> {
        self.evaluate_modifiers(id, &self.get(id)?.modifiers, frame)
    }

    /// Blender's startup scene: a cube, a light and a camera.
    pub fn startup() -> Self {
        let mut s = Scene::default();
        let cube = s.add(Object::new(0, "Cube", ObjKind::Mesh(MeshRef::new(crate::primitives::cube(2.0)))));
        let _ = cube;
        let mut light = Object::new(
            0,
            "Light",
            ObjKind::Light(Light { kind: LightKind::Point, color: [1.0; 3], power: 1000.0, spot_angle: 45.0 }),
        );
        light.location = Vec3::new(4.08, 1.0, 5.9);
        s.add(light);
        let mut cam = Object::new(0, "Camera", ObjKind::Camera(Camera { fov_deg: 39.6, near: 0.1, far: 100.0 }));
        cam.location = Vec3::new(7.36, -6.93, 4.96);
        cam.rotation = Vec3::new(63.6, 0.0, 46.7);
        let id = s.add(cam);
        s.active_camera = Some(id);
        s
    }

    pub fn add(&mut self, mut o: Object) -> ObjId {
        o.id = self.next_id;
        self.next_id += 1;
        o.name = self.unique_name(&o.name);
        let id = o.id;
        self.objects.push(o);
        id
    }

    pub fn unique_name(&self, base: &str) -> String {
        if !self.objects.iter().any(|o| o.name == base) {
            return base.to_string();
        }
        let stem = match base.rsplit_once('.') {
            Some((s, n)) if n.len() == 3 && n.chars().all(|c| c.is_ascii_digit()) => s,
            _ => base,
        };
        (1..)
            .map(|i| format!("{stem}.{i:03}"))
            .find(|n| !self.objects.iter().any(|o| &o.name == n))
            .unwrap()
    }

    pub fn get(&self, id: ObjId) -> Option<&Object> {
        self.objects.iter().find(|o| o.id == id)
    }

    pub fn get_mut(&mut self, id: ObjId) -> Option<&mut Object> {
        self.objects.iter_mut().find(|o| o.id == id)
    }

    pub fn world_matrix(&self, id: ObjId) -> Mat4 {
        let mut m = Mat4::IDENTITY;
        let mut cur = self.get(id);
        let mut guard = 0;
        while let Some(o) = cur {
            m = o.local_matrix() * m;
            cur = o.parent.and_then(|p| self.get(p));
            guard += 1;
            if guard > 64 {
                break; // broken parent cycle
            }
        }
        m
    }

    pub fn parent_matrix(&self, id: ObjId) -> Mat4 {
        self.get(id).and_then(|o| o.parent).map(|p| self.world_matrix(p)).unwrap_or(Mat4::IDENTITY)
    }

    /// Set an object's world matrix (keeps its parent).
    pub fn set_world_matrix(&mut self, id: ObjId, world: Mat4) {
        let local = self.parent_matrix(id).inverse() * world;
        if let Some(o) = self.get_mut(id) {
            o.set_local_matrix(local);
        }
    }

    pub fn is_ancestor(&self, maybe_parent: ObjId, child: ObjId) -> bool {
        let mut cur = self.get(child).and_then(|o| o.parent);
        let mut guard = 0;
        while let Some(p) = cur {
            if p == maybe_parent {
                return true;
            }
            cur = self.get(p).and_then(|o| o.parent);
            guard += 1;
            if guard > 64 {
                return true;
            }
        }
        false
    }

    /// Parent `child` to `parent` keeping its world position.
    pub fn set_parent(&mut self, child: ObjId, parent: Option<ObjId>) -> bool {
        if let Some(p) = parent {
            if p == child || self.is_ancestor(child, p) {
                return false;
            }
        }
        let world = self.world_matrix(child);
        if let Some(o) = self.get_mut(child) {
            o.parent = parent;
        }
        self.set_world_matrix(child, world);
        true
    }

    pub fn remove(&mut self, ids: &[ObjId]) {
        // Children keep their world transform.
        for id in ids {
            let kids: Vec<ObjId> = self.objects.iter().filter(|o| o.parent == Some(*id)).map(|o| o.id).collect();
            for k in kids {
                let w = self.world_matrix(k);
                if let Some(o) = self.get_mut(k) {
                    o.parent = None;
                    o.set_local_matrix(w);
                }
            }
        }
        self.objects.retain(|o| !ids.contains(&o.id));
        if self.active_camera.is_some_and(|c| ids.contains(&c)) {
            self.active_camera = self.objects.iter().find(|o| matches!(o.kind, ObjKind::Camera(_))).map(|o| o.id);
        }
    }

    pub fn apply_animation(&mut self, frame: f32) {
        for o in &mut self.objects {
            if !o.action.curves.is_empty() {
                o.apply_animation(frame);
            }
        }
    }

    pub fn stats(&self) -> (usize, usize, usize) {
        let mut v = 0;
        let mut f = 0;
        let mut t = 0;
        for o in &self.objects {
            if let Some(m) = o.mesh() {
                v += m.verts.len();
                f += m.faces.len();
                t += m.tri_count();
            }
        }
        (v, f, t)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("scene serializes")
    }

    pub fn from_json(s: &str) -> Result<Self, String> {
        let mut sc: Scene = serde_json::from_str(s).map_err(|e| e.to_string())?;
        if sc.version > FILE_VERSION {
            return Err(format!("file version {} is newer than this app ({FILE_VERSION})", sc.version));
        }
        sc.version = FILE_VERSION;
        sc.next_id = sc.next_id.max(sc.objects.iter().map(|o| o.id + 1).max().unwrap_or(1));
        for o in &mut sc.objects {
            if let Some(m) = o.mesh_mut() {
                m.fix_layers();
            }
        }
        Ok(sc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_json() {
        let mut s = Scene::startup();
        s.objects[0].key_props(&KEY_LOC, 1.0, Interp::Bezier);
        let j = s.to_json();
        let back = Scene::from_json(&j).unwrap();
        assert_eq!(s, back);
    }

    #[test]
    fn parent_keeps_world() {
        let mut s = Scene::startup();
        let (a, b) = (s.objects[0].id, s.objects[1].id);
        s.get_mut(a).unwrap().location = Vec3::new(1.0, 2.0, 3.0);
        s.get_mut(a).unwrap().rotation = Vec3::new(0.0, 0.0, 45.0);
        let before = s.world_matrix(b);
        assert!(s.set_parent(b, Some(a)));
        let after = s.world_matrix(b);
        assert!(before.abs_diff_eq(after, 1e-3));
        assert!(!s.set_parent(a, Some(b)), "cycle must be refused");
    }

    #[test]
    fn unique_names() {
        let mut s = Scene::startup();
        s.add(Object::new(0, "Cube", ObjKind::Empty));
        s.add(Object::new(0, "Cube", ObjKind::Empty));
        let names: Vec<_> = s.objects.iter().map(|o| o.name.as_str()).collect();
        assert!(names.contains(&"Cube.001") && names.contains(&"Cube.002"));
    }
}

#[cfg(test)]
mod modeling_tests {
    use super::*;
    use crate::{csg::BooleanOp, modifiers::ModKind, primitives};

    #[test]
    fn reduction_restores_original_and_survives_save() {
        let mut scene = Scene::default();
        let original = primitives::uv_sphere(24, 16, 1.0);
        let id = scene.add(Object::new(0, "Sphere", ObjKind::Mesh(MeshRef::new(original.clone()))));
        scene.get_mut(id).unwrap().reduction = 0.5;
        assert!(scene.evaluated_mesh(id, 0.0).unwrap().tri_count() < original.tri_count());
        let mut restored: Scene = serde_json::from_str(&serde_json::to_string(&scene).unwrap()).unwrap();
        assert_eq!(restored.get(id).unwrap().reduction, 0.5);
        restored.get_mut(id).unwrap().reduction = 0.0;
        assert_eq!(restored.evaluated_mesh(id, 0.0).unwrap(), original);
        let mut old = serde_json::to_value(&scene).unwrap();
        old["objects"][0].as_object_mut().unwrap().remove("reduction");
        let old: Scene = serde_json::from_value(old).unwrap();
        assert_eq!(old.get(id).unwrap().reduction, 0.0);
    }

    #[test]
    fn targets_evaluate_their_stacks_and_cycles_terminate() {
        let mut scene = Scene::default();
        let a = scene.add(Object::new(0, "A", ObjKind::Mesh(MeshRef::new(primitives::cube(2.0)))));
        let b = scene.add(Object::new(0, "B", ObjKind::Mesh(MeshRef::new(primitives::cube(1.0)))));
        scene.get_mut(b).unwrap().modifiers.push(Modifier { enabled: true, kind: ModKind::Array { count: 2, offset: Vec3::X * 3.0 } });
        let target = scene.modifier_target(a, b, 0.0).unwrap();
        assert_eq!(target.tri_count(), 24);
        for (id, target) in [(a,b), (b,a)] {
            scene.get_mut(id).unwrap().modifiers.push(Modifier { enabled: true, kind: ModKind::Boolean { target: Some(target), op: BooleanOp::Union } });
        }
        assert!(!scene.evaluated_mesh(a, 0.0).unwrap().faces.is_empty());
    }

    #[test]
    fn boolean_targets_track_parent_transforms_and_missing_objects() {
        let mut scene = Scene::default();
        let a = scene.add(Object::new(0, "A", ObjKind::Mesh(MeshRef::new(primitives::cube(2.0)))));
        let mut parent = Object::new(0, "Parent", ObjKind::Empty);
        parent.location = Vec3::new(0.5, 0.0, 0.0);
        let p = scene.add(parent);
        let mut b = Object::new(0, "B", ObjKind::Mesh(MeshRef::new(primitives::cube(2.0))));
        b.parent = Some(p);
        b.scale.x = -1.0;
        let b = scene.add(b);
        scene.get_mut(a).unwrap().modifiers.push(Modifier { enabled: true, kind: ModKind::Boolean { target: Some(b), op: BooleanOp::Intersection } });
        let result = scene.evaluated_mesh(a, 0.0).unwrap();
        let (lo, hi) = result.bounds().unwrap();
        assert!((lo.x + 0.5).abs() < 1e-4 && (hi.x - 1.0).abs() < 1e-4);
        scene.get_mut(p).unwrap().location.x = 10.0;
        assert!(scene.evaluated_mesh(a, 0.0).unwrap().faces.is_empty());
        scene.get_mut(a).unwrap().modifiers[0].kind = ModKind::Boolean { target: Some(a), op: BooleanOp::Difference };
        assert_eq!(scene.evaluated_mesh(a, 0.0).unwrap(), primitives::cube(2.0));
    }
}
