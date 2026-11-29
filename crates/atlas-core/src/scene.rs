//! Scene data: objects, materials, lights, cameras, world and render settings.
//! Everything here is plain data saved as JSON (`.atlas` files).

use crate::anim::{Action, Interp, NamedAction, NlaStrip};
use crate::curve::CurveData;
use crate::audio::AudioClip;
use crate::constraints::{Constraint, ConstraintState, Driver};
use crate::mesh::{Mesh, MeshRef};
use crate::video::VideoSource;
use crate::modifiers::{self, EvalCtx, Modifier, SubdivQuality, Target};
use crate::rig::{Armature, ShapeKeyData, Skin};
use crate::text3d::TextData;
use crate::deform::Lattice;
use crate::metaball::{self, Ball, Metaball};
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
    /// Depth of field (focus distance, aperture, focus object).
    #[serde(default)]
    pub dof: crate::look::Dof,
    /// Own output format; `None` inherits the scene's `RenderSettings`.
    #[serde(default)]
    pub format: Option<crate::cam_format::CameraFormat>,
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
    /// Non-destructive curve: the tube mesh is regenerated from here.
    Curve(CurveData),
    /// Non-destructive 3D text: the extruded mesh is regenerated from here.
    Text(TextData),
    Light(Light),
    Camera(Camera),
    Empty,
    Armature(Armature),
    Emitter(Box<Emitter>),
    CollectionInstance(String),
    /// Grid of control points that deforms meshes (Lattice modifier).
    Lattice(Box<Lattice>),
    /// Sphere that fuses with other metaballs of the same name family.
    Meta(Metaball),
}

/// Optional artistic shading. Zero style preserves the legacy toon checkbox.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToonStyle {
    pub style: u8,
    pub bands: u8,
    pub threshold: f32,
    pub softness: f32,
    pub shadow: [f32; 3],
    pub rim: f32,
    pub specular: f32,
    pub outline: f32,
    pub outline_color: [f32; 3],
    pub silhouette: bool,
}
impl Default for ToonStyle {
    fn default() -> Self {
        Self { style: 0, bands: 3, threshold: 0.5, softness: 0.05,
            shadow: [0.35, 0.3, 0.5], rim: 0.3, specular: 0.6,
            outline: 0.0, outline_color: [0.02, 0.02, 0.03], silhouette: true }
    }
}
impl ToonStyle {
    /// Changes only artistic settings; existing texture slots stay intact.
    pub fn preset(style: u8) -> Self {
        Self { style, outline: if style == 0 || style == 3 { 0.0 } else { 2.0 },
            softness: if style == 2 { 0.0 } else { 0.05 }, ..Self::default() }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Material {
    pub base_color: [f32; 4],
    pub metallic: f32,
    pub roughness: f32,
    pub emission: f32,
    #[serde(default)]
    pub toon: bool,
    #[serde(default)]
    pub toon_style: ToonStyle,
    #[serde(default)]
    pub pure_emission: bool,
    #[serde(default = "default_uv")]
    pub uv_transform: [f32; 4],
    #[serde(default = "default_mass")]
    pub bump: f32,
    /// Image textures (multiplied with the values above).
    #[serde(default)]
    pub base_tex: crate::texture::TextureSlot,
    #[serde(default)]
    pub normal_tex: crate::texture::TextureSlot,
    #[serde(default)]
    pub emit_tex: crate::texture::TextureSlot,
    /// Extra PBR maps (grayscale, the red channel is used). Roughness and
    /// metal multiply the values above; occlusion darkens ambient light;
    /// height shifts the texture coordinates (simple parallax).
    #[serde(default)]
    pub rough_tex: crate::texture::TextureSlot,
    #[serde(default)]
    pub metal_tex: crate::texture::TextureSlot,
    #[serde(default)]
    pub ao_tex: crate::texture::TextureSlot,
    #[serde(default)]
    pub height_tex: crate::texture::TextureSlot,
    /// Glass, subsurface, clear coat, sheen, specular, anisotropy.
    #[serde(default)]
    pub surface: crate::surface::Surface,
    /// Material node graph (see `nodes.rs`); baked into the textures above.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nodes: Option<crate::nodes::NodeGraph>,
}

impl Default for Material {
    fn default() -> Self {
        Self {
            base_color: [0.8, 0.8, 0.8, 1.0],
            metallic: 0.0,
            roughness: 0.5,
            emission: 0.0,
            toon: false,
            toon_style: Default::default(),
            pure_emission: false,
            uv_transform: default_uv(),
            bump: 1.0,
            base_tex: Default::default(),
            normal_tex: Default::default(),
            emit_tex: Default::default(),
            rough_tex: Default::default(),
            metal_tex: Default::default(),
            ao_tex: Default::default(),
            height_tex: Default::default(),
            surface: Default::default(),
            nodes: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Object {
    #[serde(default)]
    pub anchor_target: Option<ObjId>,
    #[serde(default)]
    pub anchor_bone: Option<String>,
    #[serde(default)]
    pub lip_settings: crate::lipsync::LipSettings,
    #[serde(default)]
    pub attachments: Vec<crate::attachments::AnchorEvent>,
    #[serde(default)]
    pub expressions: Vec<crate::expressions::Expression>,
    /// Quick-character data: custom pose sliders and walk-cycle bookkeeping.
    #[serde(default)]
    pub quick: crate::quickchar::QuickRig,
    #[serde(default)]
    pub multires: crate::multires::Multires,
    pub id: ObjId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exchange_node: Option<u64>,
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
    #[serde(default)]
    pub strips: Vec<NlaStrip>,
    #[serde(default)]
    pub nla_base: std::collections::BTreeMap<String, f32>,
    #[serde(default = "yes")]
    pub visible: bool,
    #[serde(default = "yes")]
    pub render: bool,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub collection: String,
    /// Bone deformation of this mesh (parented to an armature).
    #[serde(default)]
    pub skin: Option<Skin>,
    /// Morph targets mixed on top of the mesh verts.
    #[serde(default)]
    pub shape_keys: ShapeKeyData,
    /// Group ID: objects with the same non-empty group are selected together.
    #[serde(default)]
    pub group: String,
    /// Master opacity multiplier (0 = fully transparent, skipped by the final render).
    #[serde(default = "default_mass")]
    pub opacity: f32,
    #[serde(default = "yes")]
    pub cast_shadow: bool,
    #[serde(default = "yes")]
    pub receive_shadow: bool,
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
    /// Frames where keys hand over to physics and back (active bodies).
    #[serde(default)]
    pub handoff: crate::physics::Handoff,
    /// Procedural shake added when the scene is evaluated (never stored in keys).
    #[serde(default)]
    pub shake: crate::camera_fx::Shake,
    /// Light extras: gobo pattern and flicker.
    #[serde(default)]
    pub light_fx: crate::cinema::LightFx,
    /// Always turn toward this object.
    #[serde(default)]
    pub look_at: Option<ObjId>,
    /// Travel with this object at a fixed offset.
    #[serde(default)]
    pub follow: Option<crate::constraints::Follow>,
    /// Parametric geometry parameters (if created or configured as a parametric shape).
    #[serde(default)]
    pub geo: Option<crate::shapegen::GeoParams>,
    /// World piece configuration (water, terrain, etc.), if any.
    #[serde(default)]
    pub world: Option<crate::world::WorldPiece>,
    /// Constraint / driver rules applied after animation, in list order.
    #[serde(default)]
    pub constraints: Vec<Constraint>,
    #[serde(default)]
    pub drivers: Vec<Driver>,
    #[serde(skip)]
    pub constraint_state: ConstraintState,
    /// Joints, force fields, soft body and fluid settings plus their baked caches.
    #[serde(default)]
    pub sim: crate::sim::ObjSim,
}

fn default_uv() -> [f32; 4] { [1.0, 1.0, 0.0, 0.0] }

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
            anchor_target: None,
            anchor_bone: None,
            lip_settings: Default::default(),
            attachments: Vec::new(),
            expressions: Vec::new(),
            quick: Default::default(),
            multires: Default::default(),
            id,
            exchange_node: None,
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
            strips: Vec::new(),
            nla_base: Default::default(),
            visible: true,
            render: true,
            locked: false,
            collection: String::new(),
            skin: None,
            shape_keys: ShapeKeyData::default(),
            group: String::new(),
            opacity: 1.0,
            cast_shadow: true,
            receive_shadow: true,
            video: None,
            physics: BodyKind::None,
            mass: 1.0,
            bounciness: 0.4,
            friction: 0.5,
            handoff: Default::default(),
            shake: Default::default(),
            light_fx: Default::default(),
            look_at: None,
            follow: None,
            geo: None,
            world: None,
            constraints: Vec::new(),
            drivers: Vec::new(),
            constraint_state: ConstraintState::default(),
            sim: Default::default(),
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

    pub fn armature(&self) -> Option<&Armature> {
        match &self.kind {
            ObjKind::Armature(a) => Some(a),
            _ => None,
        }
    }

    pub fn armature_mut(&mut self) -> Option<&mut Armature> {
        match &mut self.kind {
            ObjKind::Armature(a) => Some(a),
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
            ObjKind::Curve(_) => "Curve",
            ObjKind::Text(_) => "Text",
            ObjKind::Light(l) => match l.kind {
                LightKind::Point => "Point Light",
                LightKind::Sun => "Sun",
                LightKind::Spot => "Spot Light",
            },
            ObjKind::Camera(_) => "Camera",
            ObjKind::Empty => "Empty",
            ObjKind::Armature(_) => "Armature",
            ObjKind::Emitter(_) => "Emitter",
            ObjKind::CollectionInstance(_) => "Collection Instance",
            ObjKind::Lattice(_) => "Lattice",
            ObjKind::Meta(_) => "Metaball",
        }
    }

    pub fn icon(&self) -> &'static str {
        match &self.kind {
            ObjKind::Mesh(_) => "▲",
            ObjKind::Curve(_) => "∿",
            ObjKind::Text(_) => "¶",
            ObjKind::Light(_) => "💡",
            ObjKind::Camera(_) => "🎥",
            ObjKind::Empty => "✚",
            ObjKind::Armature(_) => "☠",
            ObjKind::Emitter(_) => "◎",
            ObjKind::CollectionInstance(_) => "📦",
            ObjKind::Lattice(_) => "▦",
            ObjKind::Meta(_) => "◍",
        }
    }

    /// Renders as a shaded surface (mesh, curve or text): takes materials,
    /// modifiers, picking and export.
    pub fn has_surface(&self) -> bool {
        matches!(self.kind, ObjKind::Mesh(_) | ObjKind::Curve(_) | ObjKind::Text(_))
    }

    /// Base mesh of generated (non-destructive) objects; `None` for the rest.
    pub fn generated_mesh(&self) -> Option<Mesh> {
        match &self.kind {
            ObjKind::Curve(c) => Some(c.build_mesh()),
            ObjKind::Text(t) => Some(t.build_mesh()),
            _ => None,
        }
    }

    /// Mesh after the modifier stack (generated objects build their base
    /// mesh from parameters first; procedural world pieces like water
    /// evaluate from their settings and animate with the frame).
    pub fn evaluated_mesh(&self, frame: f32) -> Option<Mesh> {
        self.evaluated_mesh_q(frame, SubdivQuality::VIEW)
    }

    /// Same, choosing the subdivision levels (view, render or export).
    pub fn evaluated_mesh_q(&self, frame: f32, quality: SubdivQuality) -> Option<Mesh> {
        let ev = |base: &Mesh| modifiers::evaluate_with(base, &self.modifiers, frame, &|_| None, &|_| None, &EvalCtx { quality, ..EvalCtx::none() });
        if let Some(crate::world::WorldPiece::Water(w)) = &self.world {
            let base = w.evaluate_mesh(frame, 24.0);
            return Some(if self.modifiers.is_empty() {
                base
            } else {
                ev(&base)
            });
        }
        let mut base = match &self.kind {
            ObjKind::Mesh(m) => m.get().clone(),
            ObjKind::Curve(c) => c.build_mesh(),
            ObjKind::Text(t) => t.build_mesh(),
            _ => return None,
        };
        // A baked soft body: the cached vertices replace the mesh's own.
        if let Some(verts) = self.soft_verts(frame) {
            base.verts = verts;
        }
        // Polygon reduction first (skipped entirely at 0 so untouched
        // scenes evaluate exactly as before), then the modifier stack.
        let keep = 1.0 - self.reduction.clamp(0.0, 0.95);
        let base = if keep < 1.0 { crate::decimate::decimate(&base, keep) } else { base };
        Some(ev(&base))
    }

    /// Points editable in Edit Mode: mesh verts or curve control points
    /// (local space). `None` when the object has no edit mode.
    pub fn edit_len(&self) -> Option<usize> {
        match &self.kind {
            ObjKind::Mesh(m) => Some(m.get().verts.len()),
            ObjKind::Curve(c) => Some(c.points.len()),
            _ => None,
        }
    }

    pub fn edit_point(&self, i: u32) -> Option<Vec3> {
        match &self.kind {
            ObjKind::Mesh(m) => m.get().verts.get(i as usize).copied(),
            ObjKind::Curve(c) => c.points.get(i as usize).copied(),
            _ => None,
        }
    }

    pub fn set_edit_point(&mut self, i: u32, p: Vec3) -> bool {
        let slot = match &mut self.kind {
            ObjKind::Mesh(m) => m.make_mut().verts.get_mut(i as usize),
            ObjKind::Curve(c) => c.points.get_mut(i as usize),
            _ => None,
        };
        if let Some(s) = slot {
            *s = p;
            true
        } else {
            false
        }
    }

    /// Base mesh with the shape keys mixed in (before skinning).
    pub fn shaped_mesh(&self) -> Option<Mesh> {
        self.mesh().map(|m| {
            let mut out = m.clone();
            self.shape_keys.apply(&mut out.verts);
            out
        })
    }

    // ---- Animation: property paths --------------------------------------

    pub fn get_prop(&self, path: &str) -> Option<f32> {
        if let Some(rest) = path.strip_prefix("lp.") {
            let (i, c) = lattice_path(rest)?;
            return match &self.kind {
                ObjKind::Lattice(l) => l.points.get(i).map(|p| p[c]),
                _ => None,
            };
        }
        if let Some(v) = self.get_rig_prop(path) {
            return v;
        }
        match path {
            crate::camera_fx::KEY_SHAKE_INTENSITY => return Some(self.shake.intensity),
            crate::camera_fx::KEY_SHAKE_SPEED => return Some(self.shake.speed),
            _ => {}
        }
        let (name, idx) = path.split_once('.').unwrap_or((path, "0"));
        let i: usize = idx.parse().ok()?;
        Some(match name {
            "location" => self.location[i],
            "rotation" => self.rotation[i],
            "scale" => self.scale[i],
            "color" => self.material.base_color[i],
            "emission" => self.material.emission,
            "opacity" => self.opacity,
            "uv" if i < 4 => self.material.uv_transform[i],
            "metallic" => self.material.metallic,
            "roughness" => self.material.roughness,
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

    /// Rig paths, all animated through the same F-Curves: bones
    /// (`bone.{index}.location|rotation|scale.{0..2}`), shape keys
    /// (`shape.{index}`) and IK targets (`ik.{index}.target.{0..2}`).
    /// Returns `Some` (even `Some(None)`) when the path is a rig path.
    fn get_rig_prop(&self, path: &str) -> Option<Option<f32>> {
        if let Some(rest) = path.strip_prefix("bone.") {
            let mut it = rest.split('.');
            let b: usize = it.next()?.parse().ok()?;
            let prop = it.next()?;
            let c: usize = it.next()?.parse().ok()?;
            let bone = self.armature()?.bones.get(b)?;
            return Some(match (prop, c) {
                ("location", i) if i < 3 => Some(bone.loc[i]),
                ("rotation", i) if i < 3 => Some(bone.rot[i]),
                ("scale", i) if i < 3 => Some(bone.scale[i]),
                _ => None,
            });
        }
        if let Some(rest) = path.strip_prefix("shape.") {
            let i: usize = rest.parse().ok()?;
            return Some(self.shape_keys.keys.get(i).map(|k| k.value));
        }
        if let Some(rest) = path.strip_prefix("ik.") {
            let mut it = rest.split('.');
            let k: usize = it.next()?.parse().ok()?;
            if it.next()? != "target" {
                return Some(None);
            }
            let c: usize = it.next()?.parse().ok()?;
            let chain = self.armature()?.ik.get(k)?;
            return Some(if c < 3 { Some(chain.target[c]) } else { None });
        }
        None
    }

    fn set_rig_prop(&mut self, path: &str, v: f32) -> bool {
        if let Some(rest) = path.strip_prefix("bone.") {
            let mut it = rest.split('.');
            let (Ok(b), Some(prop), Ok(c)) =
                (it.next().map(str::parse::<usize>).unwrap_or(Ok(usize::MAX)), it.next(), it.next().map(str::parse::<usize>).unwrap_or(Ok(usize::MAX)))
            else {
                return true;
            };
            if let Some(bone) = self.armature_mut().and_then(|a| a.bones.get_mut(b)) {
                match (prop, c) {
                    ("location", i) if i < 3 => bone.loc[i] = v,
                    ("rotation", i) if i < 3 => bone.rot[i] = v,
                    ("scale", i) if i < 3 => bone.scale[i] = v,
                    _ => {}
                }
            }
            return true;
        }
        if let Some(rest) = path.strip_prefix("shape.") {
            if let Ok(i) = rest.parse::<usize>() {
                if let Some(k) = self.shape_keys.keys.get_mut(i) {
                    k.value = v;
                }
            }
            return true;
        }
        if let Some(rest) = path.strip_prefix("ik.") {
            let mut it = rest.split('.');
            if let (Some(t), Some(p), Some(c)) = (it.next(), it.next(), it.next()) {
                if p == "target" {
                    if let (Ok(k), Ok(c)) = (t.parse::<usize>(), c.parse::<usize>()) {
                        if c < 3 {
                            if let Some(chain) = self.armature_mut().and_then(|a| a.ik.get_mut(k)) {
                                chain.target[c] = v;
                            }
                        }
                    }
                }
            }
            return true;
        }
        false
    }

    pub fn set_prop(&mut self, path: &str, v: f32) {
        if let Some(rest) = path.strip_prefix("lp.") {
            if let (Some((i, c)), ObjKind::Lattice(l)) = (lattice_path(rest), &mut self.kind) {
                if let Some(p) = l.points.get_mut(i) {
                    p[c] = v;
                }
            }
            return;
        }
        if self.set_rig_prop(path, v) {
            return;
        }
        match path {
            crate::camera_fx::KEY_SHAKE_INTENSITY => return self.shake.intensity = v,
            crate::camera_fx::KEY_SHAKE_SPEED => return self.shake.speed = v,
            _ => {}
        }
        let (name, idx) = path.split_once('.').unwrap_or((path, "0"));
        let Ok(i) = idx.parse::<usize>() else { return };
        match name {
            "location" if i < 3 => self.location[i] = v,
            "rotation" if i < 3 => self.rotation[i] = v,
            "scale" if i < 3 => self.scale[i] = v,
            "color" if i < 4 => self.material.base_color[i] = v,
            "emission" => self.material.emission = v,
            "opacity" => self.opacity = v.clamp(0.0, 1.0),
            "uv" if i < 4 => self.material.uv_transform[i] = v,
            "metallic" => self.material.metallic = v,
            "roughness" => self.material.roughness = v,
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

    /// Reusable rig and morph channels match names, independently of list order.
    pub(crate) fn nla_path(&self, action: &NamedAction, path: &str) -> Option<String> {
        if let Some(rest) = path.strip_prefix("bone.") {
            if !action.bone_names.is_empty() {
                let (index, property) = rest.split_once('.')?;
                let name = action.bone_names.get(index.parse::<usize>().ok()?)?;
                let target = self.armature()?.bones.iter().position(|bone| &bone.name == name)?;
                return Some(format!("bone.{target}.{property}"));
            }
        }
        if let Some(index) = path.strip_prefix("shape.") {
            if !action.shape_names.is_empty() {
                let name = action.shape_names.get(index.parse::<usize>().ok()?)?;
                let target = self.shape_keys.keys.iter().position(|key| &key.name == name)?;
                return Some(format!("shape.{target}"));
            }
        }
        Some(path.to_string())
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

/// `"<point>.<axis>"` of a lattice animation path (`lp.<point>.<axis>`).
fn lattice_path(rest: &str) -> Option<(usize, usize)> {
    let (i, c) = rest.split_once('.')?;
    let c: usize = c.parse().ok()?;
    (c < 3).then_some((i.parse().ok()?, c))
}

/// Animation paths of every lattice point (to key the whole lattice).
pub fn lattice_paths(l: &Lattice) -> Vec<String> {
    (0..l.points.len()).flat_map(|i| (0..3).map(move |c| format!("lp.{i}.{c}"))).collect()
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
    /// Video codec used by platform presets.
    #[serde(default)]
    pub codec: crate::cam_format::VideoCodec,
}

impl Default for RenderSettings {
    fn default() -> Self {
        Self { width: 1920, height: 1080, samples: 2, transparent: false, codec: Default::default() }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Scene {
    #[serde(default)]
    pub actions: Vec<NamedAction>,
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
    /// Post-processing Look (tonemap, grade, bloom, fog, lens effects…).
    #[serde(default)]
    pub look: crate::look::Look,
    /// Frame the scene was last evaluated at (drives the camera shake).
    #[serde(skip)]
    pub clock: EvalClock,
    /// Hierarchical collections of objects.
    #[serde(default)]
    pub collections: Vec<Collection>,
    /// Freehand viewport notes: each stroke is a list of world points.
    #[serde(default)]
    pub annotations: Vec<Vec<Vec3>>,
    /// Named flags on the timeline (can switch the active camera).
    #[serde(default)]
    pub markers: Vec<crate::timeline::Marker>,
    /// Loop only these frames when playing (`[start, end]`).
    #[serde(default)]
    pub preview_range: Option<[i32; 2]>,
    /// Playback speed (1 = the scene frame rate).
    #[serde(default = "crate::timeline::default_speed")]
    pub play_speed: f32,
    /// Progressive final render: passes with lens, shutter and pixel jitter.
    #[serde(default)]
    pub progressive: crate::cinema::Progressive,
    /// Jobs waiting to be rendered one after another.
    #[serde(default)]
    pub render_queue: crate::cinema::RenderQueue,
    /// Saved selection sets ("Save Selection Set").
    #[serde(default)]
    pub sel_sets: Vec<crate::selection::SelSet>,
    /// Objects hidden by "Isolate" (so it can bring back exactly those).
    #[serde(default)]
    pub isolated_hidden: Vec<ObjId>,
    /// Frame overlay (mask, thirds, safe zone) in camera view.
    #[serde(default)]
    pub frame_guides: crate::cam_format::FrameGuides,
}

/// The evaluated frame. Not saved and never counts as a change, so moving
/// along the timeline does not mark the file as modified.
#[derive(Clone, Copy, Debug, Default)]
pub struct EvalClock {
    pub frame: f32,
}

impl PartialEq for EvalClock {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// Ids being evaluated, to stop parent/constraint loops (fixed size: no
/// allocation per call).
struct Chain {
    ids: [ObjId; 64],
    n: usize,
}

impl Chain {
    fn push(&mut self, id: ObjId) -> bool {
        if self.n >= self.ids.len() || self.ids[..self.n].contains(&id) {
            return false;
        }
        self.ids[self.n] = id;
        self.n += 1;
        true
    }
}

impl Default for Scene {
    fn default() -> Self {
        Self {
            actions: Vec::new(),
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
            look: crate::look::Look::new_scene(),
            clock: EvalClock::default(),
            collections: Vec::new(),
            annotations: Vec::new(),
            markers: Vec::new(),
            preview_range: None,
            play_speed: 1.0,
            progressive: Default::default(),
            render_queue: Default::default(),
            sel_sets: Vec::new(),
            isolated_hidden: Vec::new(),
            frame_guides: Default::default(),
        }
    }
}

impl Scene {
    /// Put `ids` in one new group without asking anything. Whole groups that
    /// any of them already belonged to join too, so no object is left in a
    /// half-broken group. Returns the group name, or `None` for fewer than two.
    pub fn group_objects(&mut self, ids: &[ObjId]) -> Option<String> {
        if ids.len() < 2 {
            return None;
        }
        let mut number = 1u64;
        while self.objects.iter().any(|o| o.group == number.to_string()) {
            number += 1;
        }
        let gid = number.to_string();
        let old: Vec<String> = self.objects.iter().filter(|o| ids.contains(&o.id) && !o.group.is_empty()).map(|o| o.group.clone()).collect();
        for o in &mut self.objects {
            if ids.contains(&o.id) || (!o.group.is_empty() && old.contains(&o.group)) {
                o.group = gid.clone();
            }
        }
        Some(gid)
    }

    /// Resolve targets in the owner's local space, including their stack.
    /// Cycles and excessively deep dependency chains leave that modifier inert.
    pub fn modifier_target(&self, owner: ObjId, target: ObjId, frame: f32) -> Option<Mesh> {
        self.resolve_modifier_target(owner, target, frame, &[owner], SubdivQuality::VIEW)
    }

    fn resolve_modifier_target(&self, owner: ObjId, target: ObjId, frame: f32, path: &[ObjId], quality: SubdivQuality) -> Option<Mesh> {
        if path.contains(&target) || path.len() >= 32 { return None; }
        let inv = self.world_matrix(owner).inverse();
        if !inv.is_finite() { return None; }
        let o = self.get(target)?;
        let mut m = self.evaluate_stack(target, &o.modifiers, frame, path, quality)?;
        m.transform(inv * self.world_matrix(target));
        Some(m)
    }

    fn evaluate_stack(&self, id: ObjId, mods: &[Modifier], frame: f32, path: &[ObjId], quality: SubdivQuality) -> Option<Mesh> {
        let o = self.get(id)?;
        let mut base = o.mesh()?.clone();
        if o.sim.cloth.is_some() {if let Ok(verts)=crate::secondary::cloth_vertices(self,id,frame){base.verts=verts;}}
        // A baked soft body: the cached vertices replace the mesh's own.
        if let Some(verts) = o.soft_verts(frame) {
            base.verts = verts;
        }
        base = crate::decimate::decimate(&base, 1.0-o.reduction.clamp(0.0,0.95));
        let mut path = path.to_vec();
        path.push(id);
        let t = |target| if target == id || path.contains(&target) { None } else { self.target_data(target) };
        Some(modifiers::evaluate_with(&base, mods, frame,
            &|target| self.resolve_modifier_target(id, target, frame, &path, quality),
            &|target| self.resolve_modifier_target(id, target, frame, &path, quality).map(|m| m.verts),
            &EvalCtx { world: self.world_matrix(id), target: &t, quality }))
    }

    /// Evaluate part of a stack for making it permanent (view levels, big limit).
    pub fn evaluate_modifiers(&self, id: ObjId, mods: &[Modifier], frame: f32) -> Option<Mesh> {
        self.evaluate_stack(id, mods, frame, &[], SubdivQuality::APPLY)
    }

    pub fn evaluated_mesh(&self, id: ObjId, frame: f32) -> Option<Mesh> {
        if matches!(self.get(id)?.kind, ObjKind::Meta(_)) {
            return Some(self.metaball_mesh(id));
        }
        self.evaluate_modifiers(id, &self.get(id)?.modifiers, frame)
    }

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
        let mut cam = Object::new(0, "Camera", ObjKind::Camera(Camera { fov_deg: 39.6, near: 0.1, far: 100.0, dof: Default::default(), format: None }));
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

    /// Evaluated world matrix: parents, then Follow / Look At / shake
    /// (see `constraints`). Everything that draws, renders or exports uses it.
    /// Output format of a camera: its own, or the scene default.
    pub fn camera_format(&self, id: ObjId) -> crate::cam_format::CameraFormat {
        let inherited = crate::cam_format::CameraFormat::new(self.render.width, self.render.height, crate::cam_format::SensorFit::Auto);
        match self.get(id).map(|o| &o.kind) {
            Some(ObjKind::Camera(c)) => c.format.unwrap_or(inherited),
            _ => inherited,
        }
    }

    /// Format used to render: the active camera's, or the scene default.
    pub fn render_format(&self) -> crate::cam_format::CameraFormat {
        match self.active_camera {
            Some(id) => self.camera_format(id),
            None => crate::cam_format::CameraFormat::new(self.render.width, self.render.height, crate::cam_format::SensorFit::Auto),
        }
    }

    /// Render size `(w, h)` in pixels for the active camera.
    pub fn render_size(&self) -> (u32, u32) {
        let f = self.render_format();
        (f.width, f.height)
    }

    pub fn world_matrix(&self, id: ObjId) -> Mat4 {
        self.eval_world(id, &mut Chain { ids: [0; 64], n: 0 })
    }

    fn eval_world(&self, id: ObjId, chain: &mut Chain) -> Mat4 {
        let Some(o) = self.get(id) else { return Mat4::IDENTITY };
        if !chain.push(id) {
            return Mat4::IDENTITY; // broken parent cycle
        }
        let parent = o.parent.filter(|p| self.get(*p).is_some()).map(|p| self.eval_world(p, chain)).unwrap_or(Mat4::IDENTITY);
        let mut m = parent * o.local_matrix();
        if crate::constraints::has_rig(o) {
            let fps = self.fps.max(1) as f32;
            m = crate::constraints::apply(o, m, self.clock.frame, fps, |t| {
                (self.get(t).is_some() && !chain.ids[..chain.n].contains(&t)).then(|| self.eval_world(t, chain))
            });
        }
        if let Some(event) = o.attachments.iter().filter(|e| e.frame <= self.clock.frame).max_by(|a, b| a.frame.total_cmp(&b.frame)) {
            m = if let Some(target) = event.target {
                if !chain.ids[..chain.n].contains(&target) {
                    let mut anchor = self.eval_world(target, chain);
                    if let Some(bone) = &event.bone {
                        if let Some(arm) = self.get(target).and_then(|o| o.armature()) {
                            if let Some(index) = arm.bones.iter().position(|b| &b.name == bone) {
                                anchor *= arm.solved_globals()[index];
                            }
                        }
                    }
                    anchor * event.offset
                } else { m }
            } else { event.offset };
        }
        chain.n -= 1;
        m
    }

    /// World matrix from the object's own transform and parents only,
    /// without its Follow / Look At / shake.
    pub fn base_world_matrix(&self, id: ObjId) -> Mat4 {
        self.parent_matrix(id) * self.get(id).map(|o| o.local_matrix()).unwrap_or(Mat4::IDENTITY)
    }

    /// What a modifier may read from another object.
    pub fn target_data(&self, id: ObjId) -> Option<Target> {
        let o = self.get(id)?;
        Some(Target {
            world: self.world_matrix(id),
            mesh: match &o.kind {
                ObjKind::Mesh(m) => Some(m.clone()),
                _ => None,
            },
            lattice: match &o.kind {
                ObjKind::Lattice(l) => Some((**l).clone()),
                _ => None,
            },
        })
    }

    pub fn dependency_key(&self, id: ObjId, h: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        let Some(o) = self.get(id) else { return };
        let mat = |h: &mut dyn std::hash::Hasher, m: Mat4| {
            for f in m.to_cols_array() {
                h.write_u32(f.to_bits());
            }
        };
        match &o.kind {
            ObjKind::Mesh(_) => {
                if o.modifiers.iter().any(|m| m.enabled && m.kind.target().is_some()) {
                    mat(h, self.world_matrix(id));
                }
                for t in o.modifiers.iter().filter(|m| m.enabled).filter_map(|m| m.kind.target()) {
                    let Some(to) = self.get(t) else { continue };
                    t.hash(h);
                    mat(h, self.world_matrix(t));
                    match &to.kind {
                        ObjKind::Mesh(m) => {
                            m.ptr().hash(h);
                            // Target's own modifiers can change its shape too.
                            format!("{:?}", to.modifiers).hash(h);
                        }
                        ObjKind::Lattice(l) => {
                            l.res.hash(h);
                            for p in &l.points {
                                for c in p.to_array() {
                                    h.write_u32(c.to_bits());
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            ObjKind::Meta(_) => {
                for b in self.meta_family(id) {
                    let Some(bo) = self.get(b) else { continue };
                    b.hash(h);
                    mat(h, self.world_matrix(b));
                    format!("{:?}", bo.kind).hash(h);
                }
                mat(h, self.world_matrix(id));
            }
            _ => {}
        }
    }

    /// Metaballs that fuse with `id`: same name before the `.001` suffix.
    /// The first one in the list is the "mother" that shows the surface.
    pub fn meta_family(&self, id: ObjId) -> Vec<ObjId> {
        fn stem(n: &str) -> &str {
            match n.rsplit_once('.') {
                Some((s, d)) if d.len() == 3 && d.chars().all(|c| c.is_ascii_digit()) => s,
                _ => n,
            }
        }
        let Some(me) = self.get(id) else { return Vec::new() };
        let key = stem(&me.name);
        self.objects.iter().filter(|o| matches!(o.kind, ObjKind::Meta(_)) && stem(&o.name) == key).map(|o| o.id).collect()
    }

    /// The fused surface (for the mother) or a small marker (for the others).
    pub fn metaball_mesh(&self, id: ObjId) -> Mesh {
        let fam = self.meta_family(id);
        let Some(o) = self.get(id) else { return Mesh::default() };
        let ObjKind::Meta(mine) = &o.kind else { return Mesh::default() };
        if fam.first() != Some(&id) {
            let mut m = crate::primitives::ico_sphere(1, mine.radius * 0.25);
            m.smooth = true;
            return m;
        }
        let to_local = self.world_matrix(id).inverse();
        let balls: Vec<Ball> = fam
            .iter()
            .filter_map(|&b| {
                let bo = self.get(b)?;
                let ObjKind::Meta(mb) = &bo.kind else { return None };
                let w = to_local * self.world_matrix(b);
                let scale = w.transform_vector3(Vec3::X).length();
                Some(Ball { center: w.w_axis.truncate(), radius: mb.radius * scale, stiffness: mb.stiffness })
            })
            .collect();
        metaball::polygonize(&balls, mine.resolution)
    }

    pub fn parent_matrix(&self, id: ObjId) -> Mat4 {
        self.get(id).and_then(|o| o.parent).map(|p| self.world_matrix(p)).unwrap_or(Mat4::IDENTITY)
    }

    /// Set an object's world matrix (keeps its parent). For objects with a
    /// rig, `world` is the evaluated pose and the rig's own offset is taken
    /// out again, so moving a shaking camera does not bake the shake in.
    pub fn set_world_matrix(&mut self, id: ObjId, world: Mat4) {
        let mut world = world;
        if self.get(id).is_some_and(crate::constraints::has_rig) {
            let rig = self.base_world_matrix(id).inverse() * self.world_matrix(id);
            if rig.is_finite() && rig.determinant().abs() > 1e-8 {
                world *= rig.inverse();
            }
        }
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
            if crate::constraints::would_loop(self, child, p) {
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
        for o in &mut self.objects {
            if o.look_at.is_some_and(|t| ids.contains(&t)) {
                o.look_at = None;
            }
            if o.follow.is_some_and(|f| ids.contains(&f.target)) {
                o.follow = None;
            }
        }
        if self.active_camera.is_some_and(|c| ids.contains(&c)) {
            self.active_camera = self.objects.iter().find(|o| matches!(o.kind, ObjKind::Camera(_))).map(|o| o.id);
        }
    }

    /// Bake onto a new object, preserving the source and its strips.
    pub fn bake_strips(&mut self, id: ObjId) -> Option<ObjId> {
        let source = self.get(id)?.clone();
        if source.strips.is_empty() { return None; }
        let mut baked = source.clone();
        baked.name = format!("{} Baked", source.name);
        let mut paths: std::collections::BTreeSet<String> = source.action.curves.keys().cloned().collect();
        for strip in &source.strips {
            if let Some(action) = self.actions.iter().find(|a| a.name == strip.action) {
                paths.extend(action.animation.curves.keys().filter_map(|path| source.nla_path(action, path)));
            }
        }
        baked.action = Action::default();
        for frame in self.frame_start..=self.frame_end {
            let sampled = self.sample_animation(frame as f32);
            let object = sampled.get(id)?;
            for path in &paths {
                if let Some(value) = object.get_prop(path) {
                    baked.action.curves.entry(path.clone()).or_default().insert(frame as f32, value, Interp::Linear);
                }
            }
        }
        baked.strips.clear();
        baked.nla_base.clear();
        Some(self.add(baked))
    }

    /// Full integer-frame sampling of one named imported take into independent copies.
    pub fn bake_imported_clip(&mut self, id: ObjId, index: usize) -> Option<ObjId> {
        let selected = self.actions.get(index)?.clone();
        let clip = selected.clip.as_ref()?;
        if selected.target != Some(id) || !selected.length.is_finite() || selected.length > 100000. { return None; }
        let actions: Vec<_> = self.actions.iter().filter(|a| a.clip.as_ref() == Some(clip) && a.target.is_some_and(|target|
            target == id || self.is_ancestor(id, target) || self.is_ancestor(target, id)
                || self.get(target).and_then(|o| o.skin.as_ref()).is_some_and(|s| s.armature == id)
        )).cloned().collect();
        let mut sampling = self.clone();
        let mut ids = std::collections::BTreeSet::new();
        let mut last = 0.;
        for action in &actions {
            let target = action.target?;
            ids.insert(target);
            last = f32::max(last, action.length);
            let object = sampling.get_mut(target)?;
            object.action = Action::default();
            object.strips.clear();
            object.nla_base.clear();
            for (path, curve) in &action.animation.curves {
                if let Some(mapped) = object.nla_path(action, path) { object.action.curves.insert(mapped, curve.clone()); }
            }
        }
        if !last.is_finite() || last > 100000. { return None; }
        for object in &self.objects {
            if object.skin.as_ref().is_some_and(|s| ids.contains(&s.armature)) { ids.insert(object.id); }
        }
        let mut copies: Vec<_> = ids.iter().filter_map(|id| self.get(*id).cloned()).collect();
        for copy in &mut copies {
            copy.name = format!("{} Baked", copy.name);
            copy.action = Action::default();
            copy.strips.clear();
            copy.nla_base.clear();
        }
        for frame in 0..=last.ceil() as i32 {
            let sampled = sampling.sample_animation(frame as f32);
            for copy in &mut copies {
                let object = sampled.get(copy.id)?;
                let mut paths: Vec<String> = sampling.get(copy.id)?.action.curves.keys().cloned().collect();
                if let Some(arm) = object.armature() {
                    for bone in 0..arm.bones.len() { for prop in ["location", "rotation", "scale"] { for axis in 0..3 { paths.push(format!("bone.{bone}.{prop}.{axis}")); } } }
                }
                for path in paths {
                    if let Some(value) = object.get_prop(&path) { copy.action.curves.entry(path).or_default().insert(frame as f32, value, Interp::Linear); }
                }
            }
        }
        let mut mapping = std::collections::BTreeMap::new();
        for mut copy in copies {
            let old = copy.id;
            copy.exchange_node = None;
            let new = self.add(copy);
            mapping.insert(old, new);
        }
        for new in mapping.values() {
            let copy = self.get_mut(*new)?;
            if let Some(parent) = copy.parent { if let Some(new) = mapping.get(&parent) { copy.parent = Some(*new); } }
            if let Some(skin) = &mut copy.skin { if let Some(new) = mapping.get(&skin.armature) { skin.armature = *new; } }
            copy.look_at = None;
            copy.follow = None;
            copy.shake = Default::default();
        }
        for new in mapping.values() { self.save_action(*new); }
        mapping.get(&id).copied()
    }

    pub fn save_action(&mut self, id: ObjId) -> bool {
        let Some(object) = self.get(id) else { return false };
        let frames = object.action.key_frames();
        let (Some(first), Some(last)) = (frames.first(), frames.last()) else { return false };
        let mut animation = object.action.clone();
        for curve in animation.curves.values_mut() {
            for key in &mut curve.keys { key.frame -= first; }
        }
        let mut suffix = self.actions.len() + 1;
        while self.actions.iter().any(|action| action.name == format!("{} {suffix}", object.name)) { suffix += 1; }
        self.actions.push(NamedAction { target: None, clip: None, name: format!("{} {suffix}", object.name), animation, length: (last - first).max(1.), bone_names: object.armature().map(|arm| arm.bones.iter().map(|b| b.name.clone()).collect()).unwrap_or_default(), shape_names: object.shape_keys.keys.iter().map(|key| key.name.clone()).collect() });
        true
    }

    /// Move strip `from` to position `to` (drag-to-reorder). Later strips
    /// are layered over earlier ones, so the order changes the result.
    pub fn move_strip(&mut self, id: ObjId, from: usize, to: usize) -> bool {
        let Some(o) = self.get_mut(id) else { return false };
        if from >= o.strips.len() || to >= o.strips.len() || from == to {
            return false;
        }
        let strip = o.strips.remove(from);
        o.strips.insert(to, strip);
        true
    }

    /// Move action `from` to position `to` in the project action list.
    pub fn move_action(&mut self, from: usize, to: usize) -> bool {
        if from >= self.actions.len() || to >= self.actions.len() || from == to {
            return false;
        }
        let a = self.actions.remove(from);
        self.actions.insert(to, a);
        true
    }

    pub fn add_strip(&mut self, id: ObjId, index: usize, start: f32) -> bool {
        let Some(action) = self.actions.get(index).cloned() else { return false };
        let Some(object) = self.get_mut(id) else { return false };
        for path in action.animation.curves.keys() {
            let Some(path) = object.nla_path(&action, path) else { continue };
            if !object.nla_base.contains_key(&path) {
                if let Some(value) = object.get_prop(&path) { object.nla_base.insert(path, value); }
            }
        }
        object.strips.push(NlaStrip { action: action.name, start, ..Default::default() });
        self.frame_end = self.frame_end.max((start + action.length).ceil() as i32);
        true
    }

    /// Canonical sampling boundary for render/export callers. Always sample the
    /// same authored scene; each result owns its evaluated pose and clock.
    /// Order: authored base, object curves, NLA layers, constraints and drivers.
    pub fn sample_animation(&self, frame: f32) -> Self {
        let mut sampled = self.clone();
        sampled.apply_animation(frame);
        sampled
    }

    pub fn apply_animation(&mut self, frame: f32) {
        self.clock.frame = frame;
        if let Some(cam) = self.marker_camera(frame) {
            self.active_camera = Some(cam);
        }
        for o in &mut self.objects {
            // Restore the authored pose before every sample, including outside strips.
            for (path, value) in o.nla_base.clone() { o.set_prop(&path, value); }
            if o.strips.is_empty() { o.nla_base.clear(); }
            o.apply_animation(frame);
            for strip in o.strips.clone() {
                let Some(action) = self.actions.iter().find(|a| a.name == strip.action) else { continue };
                let Some((time, weight)) = strip.sample(action, frame) else { continue };
                for (path, curve) in &action.animation.curves {
                    let Some(path) = o.nla_path(action, path) else { continue };
                    let (Some(value), Some(base)) = (curve.eval(time), o.get_prop(&path)) else { continue };
                    let value = if strip.additive {
                        base + (value - curve.eval(0.).unwrap_or(value)) * weight
                    } else { base + (value - base) * weight };
                    o.set_prop(&path, value);
                }
            }
        }
        crate::constraints::evaluate_scene(self, frame);
    }

    pub fn apply_constraints_and_drivers(&mut self, frame: f32) {
        crate::constraints::evaluate_scene(self, frame);
    }

    /// Full mesh evaluation: shape keys, then CPU skinning, then the
    /// modifier stack. Bone, shape and IK values come from `apply_animation`.
    pub fn evaluated(&self, id: ObjId, frame: f32) -> Option<Mesh> {
        self.evaluated_q(id, frame, SubdivQuality::VIEW)
    }

    /// Same as `evaluated`, choosing the subdivision levels and face limit.
    pub fn evaluated_q(&self, id: ObjId, frame: f32, quality: SubdivQuality) -> Option<Mesh> {
        let o = self.get(id)?;
        // Procedural water animates with the frame: evaluate it directly
        // (it has no skinned base mesh to start from).
        if matches!(o.world, Some(crate::world::WorldPiece::Water(_))) {
            return o.evaluated_mesh_q(frame, quality);
        }
        if matches!(o.kind, ObjKind::Meta(_)) {
            return Some(self.metaball_mesh(id));
        }
        let Some(mut m) = o.shaped_mesh() else {
            // Curves and text: generated mesh with modifiers.
            return o.evaluated_mesh_q(frame, quality);
        };
        if o.sim.cloth.is_some() {
            if let Ok(verts) = crate::secondary::cloth_vertices(self, id, frame) { m.verts = verts; }
        }
        // A baked soft body: the cached vertices replace the mesh's own.
        if let Some(verts) = o.soft_verts(frame) {
            m.verts = verts;
        }
        if let Some(skin) = &o.skin {
            if let Some(ObjKind::Armature(arm)) = self.get(skin.armature).map(|a| &a.kind) {
                let secondary = arm.bones.iter().any(|b| b.spring.is_some()).then(|| crate::secondary::spring_pose(self, skin.armature, frame).ok()).flatten();
                m.verts = crate::rig::skinning(&m, skin, secondary.as_ref().unwrap_or(arm), self.world_matrix(id), self.world_matrix(skin.armature));
            }
        }
        // Polygon reduction first, then the modifier stack (Boolean
        // modifiers resolve their target through the scene).
        let keep = 1.0 - o.reduction.clamp(0.0, 0.95);
        if keep < 1.0 {
            m = crate::decimate::decimate(&m, keep);
        }
        Some(if o.modifiers.is_empty() {
            m
        } else {
            let path = vec![id];
            let t = |target| if target == id { None } else { self.target_data(target) };
            modifiers::evaluate_with(&m, &o.modifiers, frame,
                &|target| self.resolve_modifier_target(id, target, frame, &path, quality),
                &|target| self.resolve_modifier_target(id, target, frame, &path, quality).map(|m| m.verts),
                &EvalCtx { world: self.world_matrix(id), target: &t, quality })
        })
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
            } else if let Some(m) = o.generated_mesh() {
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
        sc.render_queue.reset_stale();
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
    fn cinema_extras_survive_save_and_old_files_still_open() {
        let mut s = Scene::startup();
        s.progressive.passes = 12;
        s.render_queue.add(crate::cinema::QueueJob { name: "A".into(), width: 320, height: 180, samples: 1, passes: 4, frame_start: 1, frame_end: 5, format: crate::cinema::JobFormat::Gif, status: crate::cinema::JobStatus::Running, transparent: false, note: String::new() });
        s.objects[0].light_fx.flicker.on = true;
        let back = Scene::from_json(&s.to_json()).unwrap();
        assert_eq!(back.progressive.passes, 12);
        assert_eq!(back.render_queue.jobs[0].status, crate::cinema::JobStatus::Waiting);
        assert!(back.objects[0].light_fx.flicker.on);
        let mut v: serde_json::Value = serde_json::from_str(&Scene::startup().to_json()).unwrap();
        v.as_object_mut().unwrap().remove("progressive");
        v.as_object_mut().unwrap().remove("render_queue");
        for o in v["objects"].as_array_mut().unwrap() { o.as_object_mut().unwrap().remove("light_fx"); }
        let old = Scene::from_json(&v.to_string()).unwrap();
        assert_eq!(old.progressive.passes, 1);
        assert!(old.render_queue.jobs.is_empty());
    }

    #[test]
    fn grouping_needs_two_and_merges_old_groups() {
        let mut s = Scene::startup();
        let mk = |s: &mut Scene| s.add(Object::new(0, "x", ObjKind::Empty));
        let (a, b, c, d) = (mk(&mut s), mk(&mut s), mk(&mut s), mk(&mut s));
        assert!(s.group_objects(&[a]).is_none());
        let g1 = s.group_objects(&[a, b]).unwrap();
        assert_eq!(s.get(a).unwrap().group, g1);
        // Grouping c with a drags b along: the old group joins the new one.
        let g2 = s.group_objects(&[c, a]).unwrap();
        assert_ne!(g1, g2);
        for id in [a, b, c] {
            assert_eq!(s.get(id).unwrap().group, g2);
        }
        assert!(s.get(d).unwrap().group.is_empty());
    }

    #[test]
    fn group_roundtrip_and_old_object_default() {
        let mut scene = Scene::startup();
        let id = scene.objects[0].id;
        scene.get_mut(id).unwrap().group = "modeling-group".into();
        let loaded = Scene::from_json(&scene.to_json()).unwrap();
        assert_eq!(loaded.get(id).unwrap().group, "modeling-group");
        let mut old: serde_json::Value = serde_json::from_str(&scene.to_json()).unwrap();
        for obj in old["objects"].as_array_mut().unwrap() {
            obj.as_object_mut().unwrap().remove("group");
        }
        let loaded = Scene::from_json(&old.to_string()).unwrap();
        assert!(loaded.objects.iter().all(|o| o.group.is_empty()));
    }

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
    fn old_files_load_without_rig_fields() {
        let json = r#"{"version":1,"objects":[{"id":1,"name":"Cube","kind":{"Mesh":{"verts":[[0.0,0.0,0.0]],"faces":[]}},"location":[0.0,0.0,0.0],"rotation":[0.0,0.0,0.0],"scale":[1.0,1.0,1.0]}],"next_id":2,"frame_start":1,"frame_end":120,"fps":24,"active_camera":null}"#;
        let s = Scene::from_json(json).unwrap();
        assert!(s.objects[0].skin.is_none());
        assert!(s.objects[0].shape_keys.is_empty());
    }

    #[test]
    fn rig_props_and_evaluation() {
        use crate::rig::Armature;
        let mut s = Scene::startup();
        let arm = s.add(Object::new(0, "Arm", ObjKind::Armature(Armature::new())));
        let mesh_id = s.objects[0].id;
        // Bone keyframing through the object action.
        let o = s.get_mut(arm).unwrap();
        o.key_props(&["bone.0.rotation.1"], 1.0, Interp::Linear);
        o.set_prop("bone.0.rotation.1", 30.0);
        assert_eq!(o.get_prop("bone.0.rotation.1"), Some(30.0));
        s.apply_animation(1.0);
        assert_eq!(s.get(arm).unwrap().get_prop("bone.0.rotation.1"), Some(0.0));
        // Skinning runs inside Scene::evaluated.
        let weights = crate::rig::Skin::automatic(s.get(mesh_id).unwrap().mesh().unwrap(), s.get(arm).unwrap().armature().unwrap(), Mat4::IDENTITY);
        let o = s.get_mut(mesh_id).unwrap();
        o.skin = Some(crate::rig::Skin { armature: arm, inverse_bind: Vec::new(), weights: weights.into() });
        let posed = s.evaluated(mesh_id, 1.0).unwrap();
        assert_eq!(posed.verts.len(), 8);
        // Shape values animate too.
        let basis = s.get(mesh_id).unwrap().mesh().unwrap().verts.clone();
        let o = s.get_mut(mesh_id).unwrap();
        o.shape_keys.basis = basis.into();
        o.shape_keys.capture(&[Vec3::Z; 8], "Up".into());
        o.key_props(&["shape.0"], 1.0, Interp::Linear);
        o.set_prop("shape.0", 0.5);
        assert_eq!(o.get_prop("shape.0"), Some(0.5));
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
    fn generated_objects_roundtrip() {
        let mut s = Scene::startup();
        s.add(Object::new(0, "Curve", ObjKind::Curve(crate::curve::CurveData::bezier())));
        s.add(Object::new(0, "Text", ObjKind::Text(TextData { text: "Hi".into(), ..Default::default() })));
        let back = Scene::from_json(&s.to_json()).unwrap();
        assert_eq!(s, back);
        // Both evaluate through the modifier stack.
        for o in back.objects.iter().skip(3) {
            let m = o.evaluated_mesh(1.0).unwrap();
            assert!(!m.faces.is_empty(), "{} has no faces", o.name);
        }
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
    fn old_files_without_new_fields_open() {
        // A version-1 file from before curves/text existed.
        let old = r#"{"version":1,"objects":[{"id":1,"name":"Cube","kind":{"Mesh":{"verts":[[0.0,0.0,0.0]],"faces":[]}},"location":[0.0,0.0,0.0],"rotation":[0.0,0.0,0.0],"scale":[1.0,1.0,1.0]}],"next_id":2,"frame_start":1,"frame_end":120,"fps":24,"active_camera":null}"#;
        let s = Scene::from_json(old).unwrap();
        assert_eq!(s.objects.len(), 1);
        assert!(s.objects[0].mesh().is_some());
    }

    #[test]
    fn generated_meshes_export() {
        // What export writes: evaluated meshes through the OBJ writer.
        let mut s = Scene::startup();
        s.add(Object::new(0, "Curve", ObjKind::Curve(crate::curve::CurveData::circle())));
        s.add(Object::new(0, "Text", ObjKind::Text(TextData { text: "Ag".into(), ..Default::default() })));
        let world: Vec<(String, Mesh)> = s
            .objects
            .iter()
            .filter(|o| o.has_surface())
            .map(|o| {
                let mut m = o.evaluated_mesh(1.0).unwrap();
                m.transform(s.world_matrix(o.id));
                (o.name.clone(), m)
            })
            .collect();
        assert_eq!(world.len(), 3);
        let back = crate::io::obj::read(&crate::io::obj::write(&world), "scene").unwrap();
        let tris: usize = back.iter().map(|i| i.mesh.tri_count()).sum();
        let want: usize = world.iter().map(|(_, m)| m.tri_count()).sum();
        assert_eq!(tris, want);
    }

    #[test]
    fn edit_points_cover_meshes_and_curves() {
        let mut s = Scene::startup();
        let curve = s.add(Object::new(0, "Curve", ObjKind::Curve(crate::curve::CurveData::bezier())));
        let mesh_id = s.objects[0].id;
        assert_eq!(s.get(mesh_id).unwrap().edit_len(), Some(8));
        assert_eq!(s.get(curve).unwrap().edit_len(), Some(4));
        assert!(s.get_mut(curve).unwrap().set_edit_point(0, Vec3::ONE));
        assert_eq!(s.get(curve).unwrap().edit_point(0), Some(Vec3::ONE));
        assert!(!s.get_mut(curve).unwrap().set_edit_point(99, Vec3::ZERO));
        assert_eq!(s.get(s.objects[1].id).unwrap().edit_len(), None);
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

#[cfg(test)]
mod material_animation_tests {
    use super::*;
    #[test]
    fn old_objects_keep_opaque_and_identity_uvs() {
        let o = Object::new(1, "Old", ObjKind::Empty);
        let mut json = serde_json::to_value(&o).unwrap();
        json.as_object_mut().unwrap().remove("opacity");
        for field in ["uv_transform", "bump", "pure_emission"] {
            json["material"].as_object_mut().unwrap().remove(field);
        }
        let old: Object = serde_json::from_value(json).unwrap();
        assert_eq!(old.opacity, 1.);
        assert_eq!(old.material.uv_transform, [1., 1., 0., 0.]);
        assert_eq!(old.material.bump, 1.);
        assert!(!old.material.pure_emission);
    }
    #[test]
    fn opacity_and_uv_keys_interpolate() {
        let mut o = Object::new(1, "Animated", ObjKind::Empty);
        o.opacity = 0.;
        o.key_props(&["opacity", "uv.2"], 1., crate::anim::Interp::Linear);
        o.opacity = 1.;
        o.material.uv_transform[2] = 1.;
        o.key_props(&["opacity", "uv.2"], 11., crate::anim::Interp::Linear);
        // Evaluate through the same property paths used by scene playback.
        for path in ["opacity", "uv.2"] {
            let curve = o.action.curves.get(path).unwrap();
            assert!((curve.eval(6.).unwrap() - 0.5).abs() < 1e-5);
        }
    }
}

#[cfg(test)]
mod deform_tests {
    use super::*;
    use crate::modifiers::ModKind;

    #[test]
    fn lattice_modifier_uses_target_object() {
        let mut s = Scene::default();
        let mut lat = Lattice::new([2, 2, 2]);
        for i in 0..lat.points.len() {
            if lat.rest_of(i).z > 0.0 {
                lat.points[i].z += 1.0;
            }
        }
        let mut lo = Object::new(0, "Lattice", ObjKind::Lattice(Box::new(lat)));
        lo.scale = Vec3::splat(2.0);
        let lid = s.add(lo);
        let mut cube = Object::new(0, "Cube", ObjKind::Mesh(MeshRef::new(crate::primitives::cube(2.0))));
        cube.modifiers.push(Modifier { kind: ModKind::Lattice { target: Some(lid), strength: 1.0 }, enabled: true });
        let cid = s.add(cube);
        let m = s.evaluated_mesh(cid, 1.0).unwrap();
        // Lattice offset 1 in its own space = 2 m (scale 2).
        assert!((m.bounds().unwrap().1.z - 3.0).abs() < 1e-4);
        // Animation path round trip.
        let o = s.get_mut(lid).unwrap();
        o.set_prop("lp.7.2", 5.0);
        assert_eq!(o.get_prop("lp.7.2"), Some(5.0));
    }

    #[test]
    fn metaballs_fuse_and_family_follows_names() {
        let mut s = Scene::default();
        let a = s.add(Object::new(0, "Ball", ObjKind::Meta(Metaball::default())));
        let mut b = Object::new(0, "Ball", ObjKind::Meta(Metaball::default()));
        b.location = Vec3::new(1.2, 0.0, 0.0);
        let b = s.add(b);
        assert_eq!(s.meta_family(b), vec![a, b]);
        let fused = s.metaball_mesh(a);
        assert!(fused.bounds().unwrap().1.x > 1.8);
        assert!(s.metaball_mesh(b).faces.len() < 100); // marker
        let other = s.add(Object::new(0, "Other", ObjKind::Meta(Metaball::default())));
        assert_eq!(s.meta_family(other), vec![other]);
    }
}

#[cfg(test)]
mod toon_compatibility_tests {
    use super::*;
    #[test]
    fn old_toon_and_textures_survive_artistic_presets() {
        let mut value = serde_json::to_value(Material { toon: true, ..Default::default() }).unwrap();
        value.as_object_mut().unwrap().remove("toon_style");
        let mut material: Material = serde_json::from_value(value).unwrap();
        assert!(material.toon);
        assert_eq!(material.toon_style, ToonStyle::default());
        material.base_tex = crate::texture::TextureSlot::from_path("paint.png");
        for style in 1..=3 {
            material.toon_style = ToonStyle::preset(style);
            let restored: Material = serde_json::from_str(&serde_json::to_string(&material).unwrap()).unwrap();
            assert_eq!(restored,material);
            assert!(restored.toon);
            assert_eq!(restored.base_tex, material.base_tex);
        }
    }
}

#[cfg(test)]
mod nla_tests {
    use super::*;
    fn animated() -> (Scene, ObjId) {
        let mut scene = Scene::startup();
        let id = scene.objects[0].id;
        let object = scene.get_mut(id).unwrap();
        object.set_prop("location.0", 0.);
        object.key_props(&["location.0"], 10., Interp::Linear);
        object.set_prop("location.0", 10.);
        object.key_props(&["location.0"], 20., Interp::Linear);
        assert!(scene.save_action(id));
        (scene, id)
    }
    #[test]
    fn repeats_speed_endpoint_and_scrubbing_do_not_drift() {
        let (mut scene, source) = animated();
        let target = scene.add(Object::new(0, "Target", ObjKind::Empty));
        scene.get_mut(target).unwrap().location.x = 20.;
        scene.add_strip(target, 0, 30.);
        let strip = &mut scene.get_mut(target).unwrap().strips[0];
        strip.repeat = 2;
        strip.speed = 2.;
        strip.influence = 0.5;
        for (frame, expected) in [(32.5, 12.5), (37.5, 12.5), (40., 15.), (31., 11.), (29., 20.), (32.5, 12.5)] {
            scene.apply_animation(frame);
            assert!((scene.get(target).unwrap().location.x - expected).abs() < 1e-4);
        }
        assert_eq!(scene.get(source).unwrap().action.curves["location.0"].keys[0].frame, 10.);
    }
    #[test]
    fn reordering_strips_changes_which_one_wins() {
        let (mut scene, _) = animated();
        let id = scene.add(Object::new(0, "Target", ObjKind::Empty));
        scene.add_strip(id, 0, 1.);
        scene.add_strip(id, 0, 6.);
        scene.apply_animation(10.);
        let top_wins = scene.get(id).unwrap().location.x;
        assert!((top_wins - 4.).abs() < 1e-4, "{top_wins}");
        assert!(scene.move_strip(id, 1, 0));
        assert_eq!(scene.get(id).unwrap().strips[0].start, 6.);
        scene.apply_animation(10.);
        let swapped = scene.get(id).unwrap().location.x;
        assert!((swapped - 9.).abs() < 1e-4, "{swapped}");
        assert!(!scene.move_strip(id, 0, 5));
        assert!(!scene.move_strip(id, 1, 1));
    }
    #[test]
    fn actions_reorder_keeping_names() {
        let (mut scene, id) = animated();
        scene.save_action(id);
        let names: Vec<_> = scene.actions.iter().map(|a| a.name.clone()).collect();
        assert!(scene.move_action(1, 0));
        assert_eq!(scene.actions[0].name, names[1]);
        assert_eq!(scene.actions[1].name, names[0]);
    }
    #[test]
    fn fades_additive_baking_and_roundtrip() {
        let (mut scene, _) = animated();
        let id = scene.add(Object::new(0, "Target", ObjKind::Empty));
        scene.get_mut(id).unwrap().location.x = 20.;
        scene.add_strip(id, 0, 1.);
        let strip = &mut scene.get_mut(id).unwrap().strips[0];
        strip.additive = true;
        strip.blend_in = 10.;
        scene.apply_animation(6.);
        assert_eq!(scene.get(id).unwrap().location.x, 22.5);
        scene.apply_animation(6.);
        assert_eq!(scene.get(id).unwrap().location.x, 22.5);
        let baked = scene.bake_strips(id).unwrap();
        assert_eq!(scene.get(id).unwrap().strips.len(), 1);
        scene.apply_animation(6.);
        assert_eq!(scene.get(baked).unwrap().location.x, 22.5);
        let mut loaded = Scene::from_json(&scene.to_json()).unwrap();
        loaded.apply_animation(6.);
        assert_eq!(loaded.get(id).unwrap().location.x, 22.5);
        let mut old = serde_json::to_value(&scene).unwrap();
        old.as_object_mut().unwrap().remove("actions");
        for object in old["objects"].as_array_mut().unwrap() {
            object.as_object_mut().unwrap().remove("strips");
            object.as_object_mut().unwrap().remove("nla_base");
        }
        assert!(Scene::from_json(&old.to_string()).unwrap().actions.is_empty());
    }
    #[test]
    fn crossfade_and_muted_missing_actions() {
        let (mut scene, _) = animated();
        let id = scene.add(Object::new(0, "Target", ObjKind::Empty));
        scene.add_strip(id, 0, 1.);
        let mut second = scene.actions[0].clone();
        second.name = "Other".into();
        for key in &mut second.animation.curves.get_mut("location.0").unwrap().keys { key.value += 10.; }
        scene.actions.push(second);
        scene.add_strip(id, 1, 1.);
        scene.get_mut(id).unwrap().strips[1].blend_in = 10.;
        scene.apply_animation(6.);
        assert_eq!(scene.get(id).unwrap().location.x, 10.);
        scene.get_mut(id).unwrap().strips[1].mute = true;
        scene.apply_animation(6.);
        assert_eq!(scene.get(id).unwrap().location.x, 5.);
        scene.actions.clear();
        scene.apply_animation(6.);
        assert_eq!(scene.get(id).unwrap().location.x, 0.);
    }
}

#[cfg(test)]
mod nla_sampling_tests {
    use super::*;
    #[test]
    fn strip_only_bones_shapes_and_transform_sample_from_authored_clone() {
        let mut scene = Scene::startup();
        let arm = scene.add(Object::new(0, "Rig", ObjKind::Armature(crate::rig::Armature::new())));
        let mesh = scene.objects[0].id;
        let basis = scene.get(mesh).unwrap().mesh().unwrap().verts.clone();
        scene.get_mut(mesh).unwrap().shape_keys.basis = basis.into();
        scene.get_mut(mesh).unwrap().shape_keys.capture(&[Vec3::Z; 8], "Up".into());
        let mut animation = Action::default();
        for path in ["location.0", "bone.0.rotation.1", "shape.0"] {
            let curve = animation.curves.entry(path.into()).or_default();
            curve.insert(0., 0., Interp::Linear);
            curve.insert(10., 1., Interp::Linear);
        }
        scene.actions.push(NamedAction { target: None, clip: None, name: "Motion".into(), animation, length: 10., bone_names: Vec::new(), shape_names: Vec::new() });
        for id in [arm, mesh] {
            scene.add_strip(id, 0, 1.);
            scene.get_mut(id).unwrap().strips[0].repeat = 2;
        }
        let json = scene.to_json();
        for frame in [16., 6., 21., 1., 6.] {
            let sampled = scene.sample_animation(frame);
            let expected = if frame == 21. { 1. } else { ((frame - 1.) % 10.) / 10. };
            assert!((sampled.get(arm).unwrap().get_prop("bone.0.rotation.1").unwrap() - expected).abs() < 1e-5);
            assert!((sampled.get(mesh).unwrap().get_prop("shape.0").unwrap() - expected).abs() < 1e-5);
            assert!((sampled.get(mesh).unwrap().location.x - expected).abs() < 1e-5);
            assert!(sampled.evaluated(mesh, frame).is_some());
        }
        assert_eq!(scene.to_json(), json);
    }
}

#[cfg(test)]
mod nla_name_tests {
    use super::*;
    #[test]
    fn reusable_bone_action_matches_name_instead_of_index() {
        let mut scene = Scene::default();
        let mut rig = crate::rig::Armature::new();
        rig.bones[0].name = "Hip".into();
        let source = scene.add(Object::new(0, "Source", ObjKind::Armature(rig.clone())));
        let object = scene.get_mut(source).unwrap();
        object.key_props(&["bone.0.rotation.1"], 1., Interp::Linear);
        object.set_prop("bone.0.rotation.1", 50.);
        object.key_props(&["bone.0.rotation.1"], 11., Interp::Linear);
        scene.save_action(source);
        rig.bones.insert(0, crate::rig::Bone::new("Unrelated", Vec3::ZERO, Vec3::Z));
        let target = scene.add(Object::new(0, "Target", ObjKind::Armature(rig)));
        scene.add_strip(target, 0, 1.);
        let sampled = scene.sample_animation(6.);
        assert_eq!(sampled.get(target).unwrap().get_prop("bone.1.rotation.1"), Some(25.));
        assert_eq!(sampled.get(target).unwrap().get_prop("bone.0.rotation.1"), Some(0.));
    }
}
