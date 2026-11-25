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
pub struct Collection {
    pub name: String,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default = "yes")]
    pub visible: bool,
    #[serde(default = "yes")]
    pub render: bool,
    #[serde(default)]
    pub excluded: bool,
}

impl Collection {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            parent: None,
            visible: true,
            render: true,
            excluded: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ObjKind {
    Mesh(MeshRef),
    Light(Light),
    Camera(Camera),
    Empty,
    Emitter(Box<Emitter>),
    CollectionInstance(String),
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

    pub fn mesh_ref(&self) -> Option<&MeshRef> {
        match &self.kind {
            ObjKind::Mesh(m) => Some(m),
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
            ObjKind::CollectionInstance(_) => "Collection Instance",
        }
    }

    pub fn icon(&self) -> &'static str {
        match &self.kind {
            ObjKind::Mesh(_) => "▲",
            ObjKind::Light(_) => "💡",
            ObjKind::Camera(_) => "🎥",
            ObjKind::Empty => "✚",
            ObjKind::Emitter(_) => "◎",
            ObjKind::CollectionInstance(_) => "📦",
        }
    }

    /// Mesh after the modifier stack.
    pub fn evaluated_mesh(&self, frame: f32) -> Option<Mesh> {
        self.mesh().map(|m| modifiers::evaluate(m, &self.modifiers, frame))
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
    /// Hierarchical collections of objects.
    #[serde(default)]
    pub collections: Vec<Collection>,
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
            collections: Vec::new(),
        }
    }
}

impl Scene {
    /// Blender's startup scene: a cube, a light and a camera.
    pub fn startup() -> Self {
        let mut s = Scene::default();
        s.collections.push(Collection::new("Collection"));
        let mut cube = Object::new(0, "Cube", ObjKind::Mesh(MeshRef::new(crate::primitives::cube(2.0))));
        cube.collection = "Collection".to_string();
        let _ = s.add(cube);
        let mut light = Object::new(
            0,
            "Light",
            ObjKind::Light(Light { kind: LightKind::Point, color: [1.0; 3], power: 1000.0, spot_angle: 45.0 }),
        );
        light.location = Vec3::new(4.08, 1.0, 5.9);
        light.collection = "Collection".to_string();
        s.add(light);
        let mut cam = Object::new(0, "Camera", ObjKind::Camera(Camera { fov_deg: 39.6, near: 0.1, far: 100.0 }));
        cam.location = Vec3::new(7.36, -6.93, 4.96);
        cam.rotation = Vec3::new(63.6, 0.0, 46.7);
        cam.collection = "Collection".to_string();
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

    pub fn collection(&self, name: &str) -> Option<&Collection> {
        self.collections.iter().find(|c| c.name == name)
    }

    pub fn collection_mut(&mut self, name: &str) -> Option<&mut Collection> {
        self.collections.iter_mut().find(|c| c.name == name)
    }

    pub fn unique_collection_name(&self, base: &str) -> String {
        let base = if base.trim().is_empty() { "Collection" } else { base.trim() };
        if !self.collections.iter().any(|c| c.name == base) {
            return base.to_string();
        }
        let stem = match base.rsplit_once('.') {
            Some((s, n)) if n.len() == 3 && n.chars().all(|c| c.is_ascii_digit()) => s,
            _ => base,
        };
        (1..)
            .map(|i| format!("{stem}.{i:03}"))
            .find(|n| !self.collections.iter().any(|c| &c.name == n))
            .unwrap()
    }

    pub fn add_collection(&mut self, name: &str, parent: Option<String>) -> String {
        let unique = self.unique_collection_name(name);
        self.collections.push(Collection {
            name: unique.clone(),
            parent,
            visible: true,
            render: true,
            excluded: false,
        });
        unique
    }

    pub fn is_collection_ancestor(&self, maybe_parent: &str, child: &str) -> bool {
        let mut cur = self.collection(child).and_then(|c| c.parent.as_deref());
        let mut guard = 0;
        while let Some(p) = cur {
            if p == maybe_parent {
                return true;
            }
            cur = self.collection(p).and_then(|c| c.parent.as_deref());
            guard += 1;
            if guard > 64 {
                return true;
            }
        }
        false
    }

    pub fn set_collection_parent(&mut self, child: &str, parent: Option<String>) -> bool {
        if let Some(ref p) = parent {
            if p == child || self.is_collection_ancestor(child, p) {
                return false;
            }
        }
        if let Some(c) = self.collection_mut(child) {
            c.parent = parent;
            true
        } else {
            false
        }
    }

    pub fn rename_collection(&mut self, old: &str, new: &str) -> String {
        if old == new || new.trim().is_empty() {
            return old.to_string();
        }
        let unique = self.unique_collection_name(new);
        if let Some(c) = self.collection_mut(old) {
            c.name = unique.clone();
        }
        for o in &mut self.objects {
            if o.collection == old {
                o.collection = unique.clone();
            }
            if let ObjKind::CollectionInstance(ref mut iname) = o.kind {
                if iname == old {
                    *iname = unique.clone();
                }
            }
        }
        for c in &mut self.collections {
            if c.parent.as_deref() == Some(old) {
                c.parent = Some(unique.clone());
            }
        }
        unique
    }

    pub fn remove_collection(&mut self, name: &str, delete_objects: bool) {
        let parent = self.collection(name).and_then(|c| c.parent.clone());
        if delete_objects {
            let ids: Vec<ObjId> = self.objects.iter().filter(|o| o.collection == name).map(|o| o.id).collect();
            self.remove(&ids);
        } else {
            let fallback = parent.clone().unwrap_or_default();
            for o in &mut self.objects {
                if o.collection == name {
                    o.collection = fallback.clone();
                }
            }
        }
        for c in &mut self.collections {
            if c.parent.as_deref() == Some(name) {
                c.parent = parent.clone();
            }
        }
        self.collections.retain(|c| c.name != name);
    }

    pub fn is_collection_visible(&self, name: &str) -> bool {
        let mut cur = Some(name);
        let mut guard = 0;
        while let Some(cname) = cur {
            if let Some(col) = self.collection(cname) {
                if !col.visible {
                    return false;
                }
                cur = col.parent.as_deref();
            } else {
                break;
            }
            guard += 1;
            if guard > 64 { break; }
        }
        true
    }

    pub fn is_collection_render(&self, name: &str) -> bool {
        let mut cur = Some(name);
        let mut guard = 0;
        while let Some(cname) = cur {
            if let Some(col) = self.collection(cname) {
                if !col.render {
                    return false;
                }
                cur = col.parent.as_deref();
            } else {
                break;
            }
            guard += 1;
            if guard > 64 { break; }
        }
        true
    }

    pub fn is_collection_excluded(&self, name: &str) -> bool {
        let mut cur = Some(name);
        let mut guard = 0;
        while let Some(cname) = cur {
            if let Some(col) = self.collection(cname) {
                if col.excluded {
                    return true;
                }
                cur = col.parent.as_deref();
            } else {
                break;
            }
            guard += 1;
            if guard > 64 { break; }
        }
        false
    }

    pub fn is_obj_visible(&self, o: &Object) -> bool {
        if !o.visible {
            return false;
        }
        if o.collection.is_empty() {
            return true;
        }
        !self.is_collection_excluded(&o.collection) && self.is_collection_visible(&o.collection)
    }

    pub fn is_obj_rendered(&self, o: &Object) -> bool {
        if !o.render {
            return false;
        }
        if o.collection.is_empty() {
            return true;
        }
        !self.is_collection_excluded(&o.collection) && self.is_collection_render(&o.collection)
    }

    /// Linked duplicate (Alt+D): a copy that shares the mesh data (same `Arc`),
    /// so it costs no extra memory and edits to the mesh reach every copy.
    pub fn duplicate_linked(&mut self, id: ObjId) -> Option<ObjId> {
        let o = self.get(id)?.clone();
        Some(self.add(o))
    }

    /// After `src` got new mesh data (edit / sculpt), give the same data to
    /// every object that still shared the old one (`old_ptr`): that is what
    /// keeps linked duplicates linked. Returns how many objects were updated.
    pub fn share_mesh_from(&mut self, src: ObjId, old_ptr: usize) -> usize {
        let Some(new) = self.get(src).and_then(|o| o.mesh_ref()).cloned() else { return 0 };
        if new.ptr() == old_ptr {
            return 0;
        }
        let mut n = 0;
        for o in &mut self.objects {
            if o.id != src {
                if let ObjKind::Mesh(m) = &mut o.kind {
                    if m.ptr() == old_ptr {
                        *m = new.clone();
                        n += 1;
                    }
                }
            }
        }
        n
    }

    /// How many mesh objects use the same mesh data as `id` (including itself).
    pub fn mesh_users(&self, id: ObjId) -> usize {
        let Some(ptr) = self.get(id).and_then(|o| o.mesh_ref()).map(|m| m.ptr()) else { return 0 };
        self.objects.iter().filter(|o| o.mesh_ref().is_some_and(|m| m.ptr() == ptr)).count()
    }

    /// Give `id` its own private copy of the mesh (Blender's "Make Single User").
    pub fn make_single_user(&mut self, id: ObjId) {
        if let Some(m) = self.get(id).and_then(|o| o.mesh_ref().cloned()) {
            let own = MeshRef::new(m.get().clone());
            if let Some(o) = self.get_mut(id) {
                o.kind = ObjKind::Mesh(own);
            }
        }
    }

    /// Sub-collections directly under `parent` (`None` = top level).
    pub fn child_collections(&self, parent: Option<&str>) -> Vec<&Collection> {
        self.collections
            .iter()
            .filter(|c| match (&c.parent, parent) {
                (None, None) => true,
                (Some(p), Some(q)) => p == q && c.name != *q,
                // A collection whose parent vanished is shown at the top.
                (Some(p), None) => self.collection(p).is_none(),
                _ => false,
            })
            .collect()
    }

    /// A collection and every collection below it.
    pub fn collection_tree(&self, name: &str) -> Vec<String> {
        let mut out = vec![name.to_string()];
        let mut i = 0;
        while i < out.len() && out.len() < 1024 {
            let cur = out[i].clone();
            for c in self.child_collections(Some(&cur)) {
                if !out.contains(&c.name) {
                    out.push(c.name.clone());
                }
            }
            i += 1;
        }
        out
    }

    /// Move objects into a collection (`""` = no collection).
    pub fn move_to_collection(&mut self, ids: &[ObjId], col: &str) {
        for o in &mut self.objects {
            if ids.contains(&o.id) {
                o.collection = col.to_string();
            }
        }
    }

    /// Direct children of an object.
    pub fn children_of(&self, id: ObjId) -> Vec<ObjId> {
        self.objects.iter().filter(|o| o.parent == Some(id)).map(|o| o.id).collect()
    }

    /// Children, grandchildren, … of an object.
    pub fn descendants(&self, id: ObjId) -> Vec<ObjId> {
        let mut out = self.children_of(id);
        let mut i = 0;
        while i < out.len() && out.len() < 100_000 {
            for k in self.children_of(out[i]) {
                if !out.contains(&k) && k != id {
                    out.push(k);
                }
            }
            i += 1;
        }
        out
    }

    /// Whether `o` is drawn in the viewport (`for_render = false`) or in
    /// renders. Object flags and collection flags (hide / render / exclude,
    /// inherited from parent collections) are combined here.
    pub fn shows(&self, o: &Object, for_render: bool) -> bool {
        if for_render {
            o.visible && self.is_obj_rendered(o)
        } else {
            self.is_obj_visible(o)
        }
    }

    /// The meshes a collection instance draws, each with its full model
    /// matrix (instance transform × the member's own world transform).
    /// Instances of instances are followed up to a small depth.
    pub fn instance_items(&self, instance: ObjId) -> Vec<(ObjId, Mat4)> {
        let mut out = Vec::new();
        self.collect_instance(instance, self.world_matrix(instance), 0, &mut out);
        out
    }

    fn collect_instance(&self, instance: ObjId, base: Mat4, depth: usize, out: &mut Vec<(ObjId, Mat4)>) {
        let Some(ObjKind::CollectionInstance(name)) = self.get(instance).map(|o| &o.kind) else { return };
        if depth > 4 || self.collection(name).is_none() {
            return;
        }
        for col in self.collection_tree(name) {
            for o in self.objects.iter().filter(|o| o.collection == col && o.id != instance && o.visible) {
                let m = base * self.world_matrix(o.id);
                match o.kind {
                    ObjKind::Mesh(_) => out.push((o.id, m)),
                    ObjKind::CollectionInstance(_) => self.collect_instance(o.id, m, depth + 1, out),
                    _ => {}
                }
            }
        }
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
        for o in &sc.objects {
            if !o.collection.is_empty() && !sc.collections.iter().any(|c| c.name == o.collection) {
                sc.collections.push(Collection::new(&o.collection));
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

    #[test]
    fn collections_hierarchy_and_visibility() {
        let mut s = Scene::startup();
        let sub = s.add_collection("Props", Some("Collection".to_string()));
        assert_eq!(sub, "Props");
        assert!(s.is_collection_ancestor("Collection", "Props"));
        assert!(!s.is_collection_ancestor("Props", "Collection"));

        let mut obj = Object::new(0, "Chair", ObjKind::Empty);
        obj.collection = "Props".to_string();
        let oid = s.add(obj);

        assert!(s.is_obj_visible(s.get(oid).unwrap()));
        assert!(s.is_obj_rendered(s.get(oid).unwrap()));

        // Hide parent collection -> object becomes hidden in viewport
        s.collection_mut("Collection").unwrap().visible = false;
        assert!(!s.is_obj_visible(s.get(oid).unwrap()));
        // Still rendered since render is true
        assert!(s.is_obj_rendered(s.get(oid).unwrap()));

        // Exclude parent collection -> object is neither visible nor rendered
        s.collection_mut("Collection").unwrap().visible = true;
        s.collection_mut("Collection").unwrap().excluded = true;
        assert!(!s.is_obj_visible(s.get(oid).unwrap()));
        assert!(!s.is_obj_rendered(s.get(oid).unwrap()));
    }

    #[test]
    fn collection_rename_updates_references() {
        let mut s = Scene::startup();
        s.add_collection("Furniture", None);
        s.add_collection("Chairs", Some("Furniture".to_string()));
        let mut obj = Object::new(0, "Stool", ObjKind::Empty);
        obj.collection = "Chairs".to_string();
        let oid = s.add(obj);

        let inst = s.add(Object::new(0, "Inst", ObjKind::CollectionInstance("Chairs".to_string())));

        let new_name = s.rename_collection("Chairs", "Seating");
        assert_eq!(new_name, "Seating");
        assert_eq!(s.get(oid).unwrap().collection, "Seating");
        assert_eq!(s.collection("Seating").unwrap().parent.as_deref(), Some("Furniture"));
        if let ObjKind::CollectionInstance(ref target) = s.get(inst).unwrap().kind {
            assert_eq!(target, "Seating");
        } else {
            panic!("expected CollectionInstance");
        }
    }

    #[test]
    fn linked_duplicates_share_mesh_arc() {
        use std::sync::Arc;
        let mut s = Scene::startup();
        let cube_id = s.objects.iter().find(|o| matches!(o.kind, ObjKind::Mesh(_))).map(|o| o.id).unwrap();
        let dup_id = s.duplicate_linked(cube_id).unwrap();

        let m1 = s.get(cube_id).unwrap().mesh_ref().unwrap();
        let m2 = s.get(dup_id).unwrap().mesh_ref().unwrap();
        assert!(Arc::ptr_eq(&m1.0, &m2.0), "linked duplicate must share the exact same Arc<Mesh>");
    }

    #[test]
    fn edits_reach_linked_duplicates_only() {
        let mut s = Scene::startup();
        let a = s.objects.iter().find(|o| o.mesh().is_some()).unwrap().id;
        let b = s.duplicate_linked(a).unwrap();
        let c = s.add(s.get(a).unwrap().clone()); // plain copy also shares until edited
        assert_eq!(s.mesh_users(a), 3);
        s.make_single_user(c);
        assert_eq!(s.mesh_users(a), 2);
        let old = s.get(a).unwrap().mesh_ref().unwrap().ptr();
        s.get_mut(a).unwrap().mesh_mut().unwrap().verts[0].x += 5.0;
        // `a` split off on write (copy-on-write); the link is restored explicitly.
        assert_eq!(s.mesh_users(b), 1);
        assert_eq!(s.share_mesh_from(a, old), 1);
        assert_eq!(s.mesh_users(a), 2);
        assert_eq!(s.get(b).unwrap().mesh().unwrap().verts[0], s.get(a).unwrap().mesh().unwrap().verts[0]);
        assert_ne!(s.get(c).unwrap().mesh().unwrap().verts[0], s.get(a).unwrap().mesh().unwrap().verts[0]);
    }

    #[test]
    fn instances_expand_collection_members() {
        let mut s = Scene::startup();
        s.add_collection("Props", None);
        s.add_collection("Small", Some("Props".to_string()));
        let mut m1 = Object::new(0, "A", ObjKind::Mesh(MeshRef::new(crate::primitives::cube(1.0))));
        m1.collection = "Props".into();
        m1.location = Vec3::X;
        s.add(m1);
        let mut m2 = Object::new(0, "B", ObjKind::Mesh(MeshRef::new(crate::primitives::cube(1.0))));
        m2.collection = "Small".into();
        s.add(m2);
        let mut inst = Object::new(0, "Inst", ObjKind::CollectionInstance("Props".into()));
        inst.location = Vec3::new(0.0, 10.0, 0.0);
        let iid = s.add(inst);
        let items = s.instance_items(iid);
        assert_eq!(items.len(), 2);
        assert!(items.iter().any(|(_, m)| (m.w_axis.truncate() - Vec3::new(1.0, 10.0, 0.0)).length() < 1e-4));
        // An instance placed inside the collection it instances must not loop forever.
        s.get_mut(iid).unwrap().collection = "Props".into();
        assert!(s.instance_items(iid).len() <= 2);
    }

    #[test]
    fn collection_tree_and_descendants() {
        let mut s = Scene::startup();
        s.add_collection("A", None);
        s.add_collection("B", Some("A".into()));
        s.add_collection("C", Some("B".into()));
        assert_eq!(s.collection_tree("A"), vec!["A", "B", "C"]);
        assert!(!s.set_collection_parent("A", Some("C".into())), "no loops");
        let p = s.add(Object::new(0, "P", ObjKind::Empty));
        let k = s.add(Object::new(0, "K", ObjKind::Empty));
        let g = s.add(Object::new(0, "G", ObjKind::Empty));
        s.set_parent(k, Some(p));
        s.set_parent(g, Some(k));
        assert_eq!(s.children_of(p), vec![k]);
        assert_eq!(s.descendants(p), vec![k, g]);
        s.remove_collection("B", false);
        assert_eq!(s.collection("C").unwrap().parent.as_deref(), Some("A"));
    }

    #[test]
    fn old_files_without_collections_load() {
        let mut s = Scene::startup();
        s.collections.clear();
        for o in &mut s.objects {
            o.collection.clear();
        }
        let json = s.to_json().replace("\"collections\":[],", "");
        let back = Scene::from_json(&json).unwrap();
        assert!(back.collections.is_empty());
        assert!(back.objects.iter().all(|o| back.is_obj_visible(o)));
    }
}
