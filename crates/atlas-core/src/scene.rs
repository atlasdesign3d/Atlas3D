//! Scene data: objects, materials, lights, cameras, world and render settings.
//! Everything here is plain data saved as JSON (`.atlas` files).

use crate::anim::{Action, Interp, NamedAction, NlaStrip};
use crate::curve::{CurveData, CurveKind};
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
use std::hash::{Hash, Hasher};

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
    /// 2D strokes drawn in 3D space, animated per key frame (`pencil.rs`).
    Pencil(Box<crate::pencil::Pencil>),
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
    /// An empty made by a model import only to hold the file's node tree
    /// (bones, groups). It is not drawn unless selected, so imported
    /// characters do not show a black cross on every joint.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub import_helper: bool,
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
    /// Additional material slots (slot 0 is `material`; slot `i >= 1` is `extra_materials[i - 1]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_materials: Vec<Material>,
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
    /// Non-destructive `.atlas-fx` rack (surface, geometry, generator instances).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fx_rack: Vec<crate::fx_macro::FxInstance>,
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
            import_helper: false,
            name: name.into(),
            kind,
            location: Vec3::ZERO,
            rotation: Vec3::ZERO,
            scale: Vec3::ONE,
            parent: None,
            material: Material::default(),
            extra_materials: Vec::new(),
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
            fx_rack: Vec::new(),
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

    /// Number of material slots on this object (always >= 1; slot 0 is `material`).
    #[inline]
    pub fn material_slot_count(&self) -> usize {
        1 + self.extra_materials.len()
    }

    /// Material for `slot` (0 = primary `material`, `i >= 1` = `extra_materials[i - 1]`,
    /// falling back to `material` if out of bounds).
    #[inline]
    pub fn material_at(&self, slot: u16) -> &Material {
        if slot == 0 {
            &self.material
        } else {
            self.extra_materials.get(slot as usize - 1).unwrap_or(&self.material)
        }
    }

    /// Mutable access to material `slot`.
    #[inline]
    pub fn material_at_mut(&mut self, slot: u16) -> Option<&mut Material> {
        if slot == 0 {
            Some(&mut self.material)
        } else {
            self.extra_materials.get_mut(slot as usize - 1)
        }
    }

    /// Append a new material slot and return its slot index (`>= 1`).
    pub fn add_material_slot(&mut self, mat: Material) -> u16 {
        let idx = self.material_slot_count().min(u16::MAX as usize) as u16;
        self.extra_materials.push(mat);
        idx
    }

    /// Return the slot index of an existing identical material on this object,
    /// or append `mat` as a new extra slot and return its index.
    pub fn find_or_add_material_slot(&mut self, mat: &Material) -> u16 {
        if self.material == *mat {
            return 0;
        }
        if let Some(pos) = self.extra_materials.iter().position(|m| m == mat) {
            return (pos + 1).min(u16::MAX as usize) as u16;
        }
        self.add_material_slot(mat.clone())
    }

    /// Remove an extra material slot (`slot >= 1`), remapping any mesh face indices.
    pub fn remove_material_slot(&mut self, slot: u16) -> bool {
        if slot == 0 || (slot as usize - 1) >= self.extra_materials.len() {
            return false;
        }
        self.extra_materials.remove(slot as usize - 1);
        if let Some(m) = self.mesh_mut() {
            if !m.face_materials.is_empty() {
                for s in &mut m.face_materials {
                    if *s == slot {
                        *s = 0;
                    } else if *s > slot {
                        *s -= 1;
                    }
                }
                m.compact_face_materials();
            }
        }
        true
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
            ObjKind::Pencil(_) => "Drawing",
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
            ObjKind::Pencil(_) => "✏",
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

    /// Modifiers plus any enabled Geometry / ModifierStack `.atlas-fx` instances.
    pub fn effective_modifiers(&self) -> Vec<Modifier> {
        let mut out = self.modifiers.clone();
        for fx in &self.fx_rack {
            if !fx.enabled {
                continue;
            }
            out = fx.apply_fx_to_modifiers(&out);
            if let Some(g) = fx.apply_fx_to_geometry_graph() {
                out.push(Modifier {
                    kind: crate::modifiers::ModKind::Nodes { graph: Box::new(g) },
                    enabled: true,
                });
            }
        }
        out
    }

    /// True if any enabled `.atlas-fx` instance contributes geometry modifiers or graphs.
    pub fn has_geometry_fx(&self) -> bool {
        self.fx_rack.iter().any(|fx| {
            fx.enabled
                && matches!(
                    fx.package.payload,
                    crate::fx_macro::FxPayload::ModifierStack(_)
                        | crate::fx_macro::FxPayload::GeometryGraph(_)
                        | crate::fx_macro::FxPayload::Composite(_)
                )
        })
    }

    /// Base material with enabled `.atlas-fx` `MaterialField` bindings applied.
    pub fn effective_material(&self) -> Material {
        let mut mat = self.material.clone();
        for fx in &self.fx_rack {
            if fx.enabled {
                fx.apply_fx_to_material(&mut mat);
            }
        }
        mat
    }

    /// True if any enabled `.atlas-fx` card affects this object's surface material.
    pub fn has_surface_fx(&self) -> bool {
        self.fx_rack.iter().any(|fx| {
            fx.enabled
                && (fx.package.category == crate::fx_macro::FxCategory::Surface
                    || matches!(fx.package.payload, crate::fx_macro::FxPayload::MaterialGraph(_))
                    || fx.has_material_bindings())
        })
    }

    /// Compiled live GPU `GlslMaterial` and packed `u_fx_knobs[4]` uniforms from
    /// the last enabled Surface `MaterialGraph` FX on this object, if any.
    pub fn active_surface_fx_glsl(&self) -> Option<(crate::nodes::GlslMaterial, [[f32; 4]; 4])> {
        for fx in self.fx_rack.iter().rev() {
            if !fx.enabled {
                continue;
            }
            if let Some(g) = fx.apply_fx_to_material_graph() {
                if let Some(glsl) = g.to_glsl_pbr() {
                    return Some((glsl, fx.knob_uniform_array()));
                }
            }
        }
        None
    }

    /// Same, choosing the subdivision levels (view, render or export).
    pub fn evaluated_mesh_q(&self, frame: f32, quality: SubdivQuality) -> Option<Mesh> {
        let eff_mods = if self.has_geometry_fx() { Some(self.effective_modifiers()) } else { None };
        let mods_slice: &[Modifier] = eff_mods.as_deref().unwrap_or(&self.modifiers);
        let ev = |base: &Mesh| modifiers::evaluate_with(base, mods_slice, frame, &|_| None, &|_| None, &EvalCtx { quality, ..EvalCtx::none() });
        if let Some(crate::world::WorldPiece::Water(w)) = &self.world {
            let base = w.evaluate_mesh(frame, 24.0);
            return Some(if mods_slice.is_empty() {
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

    #[inline]
    pub fn get_prop(&self, path: &str) -> Option<f32> {
        get_prop_fields(
            &self.kind,
            &self.shape_keys,
            &self.shake,
            &self.location,
            &self.rotation,
            &self.scale,
            &self.material,
            self.opacity,
            path,
        )
    }

    #[inline]
    pub fn set_prop(&mut self, path: &str, v: f32) {
        set_prop_fields(
            &mut self.kind,
            &mut self.shape_keys,
            &mut self.shake,
            &mut self.location,
            &mut self.rotation,
            &mut self.scale,
            &mut self.material,
            &mut self.opacity,
            path,
            v,
        );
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
        if self.action.curves.is_empty() {
            return;
        }
        for (p, c) in &self.action.curves {
            if let Some(v) = c.eval(frame) {
                set_prop_fields(
                    &mut self.kind,
                    &mut self.shape_keys,
                    &mut self.shake,
                    &mut self.location,
                    &mut self.rotation,
                    &mut self.scale,
                    &mut self.material,
                    &mut self.opacity,
                    p,
                    v,
                );
            }
        }
    }

    /// Zero-allocation deterministic hash of every object-local input that
    /// affects mesh evaluation: base geometry (`MeshRef::ptr`, `CurveData`,
    /// `TextData`, `Metaball`, `Lattice`), modifiers, `reduction`, cloth/cache
    /// simulation state, `WorldPiece`, `ShapeKeyData`, and `Skin` (using
    /// `Shared` pointer identity for `Skin.weights` in O(1)).
    pub fn hash_object_eval_state<H: Hasher>(&self, h: &mut H) {
        match &self.kind {
            ObjKind::Mesh(m) => {
                0u8.hash(h);
                m.cache_key().hash(h);
            }
            ObjKind::Curve(c) => {
                1u8.hash(h);
                hash_curve_data(h, c);
            }
            ObjKind::Text(t) => {
                2u8.hash(h);
                hash_text_data(h, t);
            }
            ObjKind::Meta(m) => {
                3u8.hash(h);
                hash_metaball(h, m);
            }
            ObjKind::Lattice(l) => {
                4u8.hash(h);
                l.res.hash(h);
                l.points.len().hash(h);
                for p in &l.points {
                    hash_vec3(h, *p);
                }
            }
            ObjKind::Light(_) => 5u8.hash(h),
            ObjKind::Camera(_) => 6u8.hash(h),
            ObjKind::Empty => 7u8.hash(h),
            ObjKind::Armature(_) => 8u8.hash(h),
            ObjKind::Emitter(_) => 9u8.hash(h),
            ObjKind::CollectionInstance(name) => {
                10u8.hash(h);
                name.hash(h);
            }
            ObjKind::Pencil(p) => {
                11u8.hash(h);
                p.stroke_count().hash(h);
            }
        }

        self.modifiers.len().hash(h);
        for md in &self.modifiers {
            md.hash_state(h);
        }
        self.fx_rack.len().hash(h);
        for fx in &self.fx_rack {
            fx.hash_state(h);
        }
        h.write_u32(self.reduction.to_bits());

        // Cloth, secondary collider, and baked vertex cache.
        match &self.sim.cloth {
            Some(c) => {
                1u8.hash(h);
                c.pins.len().hash(h);
                for &pin in &c.pins {
                    pin.hash(h);
                }
                h.write_u32(c.stiffness.to_bits());
                h.write_u32(c.damping.to_bits());
                h.write_u32(c.gravity.to_bits());
            }
            None => 0u8.hash(h),
        }
        match &self.sim.secondary_collider {
            Some(cap) => {
                1u8.hash(h);
                hash_vec3(h, cap.a);
                hash_vec3(h, cap.b);
                h.write_u32(cap.radius.to_bits());
            }
            None => 0u8.hash(h),
        }
        match &self.sim.cache {
            Some(cache) => {
                1u8.hash(h);
                let kind_tag: u8 = match cache.kind {
                    crate::sim::CacheKind::Verts => 0,
                    crate::sim::CacheKind::Points => 1,
                };
                kind_tag.hash(h);
                cache.start.hash(h);
                cache.n.hash(h);
                h.write_u32(cache.size.to_bits());
                (std::sync::Arc::as_ptr(&cache.data) as usize).hash(h);
                cache.data.len().hash(h);
            }
            None => 0u8.hash(h),
        }

        // WorldPiece (Water / Terrain / Trees).
        match &self.world {
            Some(crate::world::WorldPiece::Water(w)) => {
                1u8.hash(h);
                let preset_tag: u8 = match w.preset {
                    crate::world::WaterPreset::Sea => 0,
                    crate::world::WaterPreset::Lake => 1,
                    crate::world::WaterPreset::Pool => 2,
                    crate::world::WaterPreset::Lava => 3,
                };
                preset_tag.hash(h);
                h.write_u32(w.amount.to_bits());
                h.write_u32(w.speed.to_bits());
                h.write_u32(w.size.to_bits());
                w.subdiv.hash(h);
            }
            Some(crate::world::WorldPiece::Terrain(t)) => {
                2u8.hash(h);
                let preset_tag: u8 = match t.preset {
                    crate::world::TerrainPreset::Hills => 0,
                    crate::world::TerrainPreset::Mountains => 1,
                    crate::world::TerrainPreset::Desert => 2,
                    crate::world::TerrainPreset::Island => 3,
                };
                preset_tag.hash(h);
                h.write_u32(t.amount.to_bits());
                t.seed.hash(h);
                t.trees.hash(h);
                h.write_u32(t.tree_density.to_bits());
            }
            Some(crate::world::WorldPiece::Trees) => 3u8.hash(h),
            None => 0u8.hash(h),
        }

        // ShapeKeyData (pointer + length + per-key scalar value).
        let sk = &self.shape_keys;
        (&*sk.basis as *const Vec<Vec3> as usize).hash(h);
        sk.basis.len().hash(h);
        (&*sk.keys as *const Vec<crate::rig::ShapeKey> as usize).hash(h);
        sk.keys.len().hash(h);
        for k in sk.keys.iter() {
            k.name.hash(h);
            k.delta.len().hash(h);
            (k.delta.as_ptr() as usize).hash(h);
            h.write_u32(k.value.to_bits());
        }

        // Skin (armature, inverse_bind, and O(1) Shared pointer identity of weights).
        match &self.skin {
            Some(skin) => {
                1u8.hash(h);
                skin.armature.hash(h);
                skin.inverse_bind.len().hash(h);
                for m in &skin.inverse_bind {
                    for c in m.to_cols_array() {
                        h.write_u32(c.to_bits());
                    }
                }
                (&*skin.weights as *const std::collections::BTreeMap<String, Vec<f32>> as usize).hash(h);
                skin.weights.len().hash(h);
            }
            None => 0u8.hash(h),
        }
    }
}

#[inline]
fn hash_vec3<H: Hasher>(h: &mut H, v: Vec3) {
    h.write_u32(v.x.to_bits());
    h.write_u32(v.y.to_bits());
    h.write_u32(v.z.to_bits());
}

fn hash_curve_data<H: Hasher>(h: &mut H, c: &CurveData) {
    let kind_tag: u8 = match c.kind {
        CurveKind::Bezier => 0,
        CurveKind::Poly => 1,
    };
    kind_tag.hash(h);
    c.points.len().hash(h);
    for p in &c.points {
        hash_vec3(h, *p);
    }
    h.write_u32(c.radius.to_bits());
    c.sides.hash(h);
    c.closed.hash(h);
    c.taper.hash(h);
    c.resolution.hash(h);
}

fn hash_text_data<H: Hasher>(h: &mut H, t: &TextData) {
    t.text.hash(h);
    h.write_u32(t.size.to_bits());
    h.write_u32(t.depth.to_bits());
}

fn hash_metaball<H: Hasher>(h: &mut H, m: &Metaball) {
    h.write_u32(m.radius.to_bits());
    h.write_u32(m.stiffness.to_bits());
    h.write_u32(m.resolution.to_bits());
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn get_prop_fields(
    kind: &ObjKind,
    shape_keys: &ShapeKeyData,
    shake: &crate::camera_fx::Shake,
    location: &Vec3,
    rotation: &Vec3,
    scale: &Vec3,
    material: &Material,
    opacity: f32,
    path: &str,
) -> Option<f32> {
    match path {
        "location.0" => return Some(location.x),
        "location.1" => return Some(location.y),
        "location.2" => return Some(location.z),
        "rotation.0" => return Some(rotation.x),
        "rotation.1" => return Some(rotation.y),
        "rotation.2" => return Some(rotation.z),
        "scale.0" => return Some(scale.x),
        "scale.1" => return Some(scale.y),
        "scale.2" => return Some(scale.z),
        "emission" => return Some(material.emission),
        "opacity" => return Some(opacity),
        "metallic" => return Some(material.metallic),
        "roughness" => return Some(material.roughness),
        crate::camera_fx::KEY_SHAKE_INTENSITY => return Some(shake.intensity),
        crate::camera_fx::KEY_SHAKE_SPEED => return Some(shake.speed),
        _ => {}
    }
    if let Some(rest) = path.strip_prefix("lp.") {
        let (i, c) = lattice_path(rest)?;
        return match kind {
            ObjKind::Lattice(l) => l.points.get(i).map(|p| p[c]),
            _ => None,
        };
    }
    if let Some(rest) = path.strip_prefix("bone.") {
        let mut it = rest.split('.');
        let b: usize = it.next()?.parse().ok()?;
        let prop = it.next()?;
        let c: usize = it.next()?.parse().ok()?;
        let ObjKind::Armature(arm) = kind else { return None };
        let bone = arm.bones.get(b)?;
        return match (prop, c) {
            ("location", i) if i < 3 => Some(bone.loc[i]),
            ("rotation", i) if i < 3 => Some(bone.rot[i]),
            ("scale", i) if i < 3 => Some(bone.scale[i]),
            _ => None,
        };
    }
    if let Some(rest) = path.strip_prefix("shape.") {
        let i: usize = rest.parse().ok()?;
        return shape_keys.keys.get(i).map(|k| k.value);
    }
    if let Some(rest) = path.strip_prefix("ik.") {
        let mut it = rest.split('.');
        let k: usize = it.next()?.parse().ok()?;
        if it.next()? != "target" {
            return None;
        }
        let c: usize = it.next()?.parse().ok()?;
        let ObjKind::Armature(arm) = kind else { return None };
        let chain = arm.ik.get(k)?;
        return (c < 3).then(|| chain.target[c]);
    }
    let (name, idx) = path.split_once('.').unwrap_or((path, "0"));
    let i: usize = idx.parse().ok()?;
    Some(match name {
        "location" if i < 3 => location[i],
        "rotation" if i < 3 => rotation[i],
        "scale" if i < 3 => scale[i],
        "color" if i < 4 => material.base_color[i],
        "emission" => material.emission,
        "opacity" => opacity,
        "uv" if i < 4 => material.uv_transform[i],
        "metallic" => material.metallic,
        "roughness" => material.roughness,
        "power" => match kind {
            ObjKind::Light(l) => l.power,
            _ => return None,
        },
        "fov" => match kind {
            ObjKind::Camera(c) => c.fov_deg,
            _ => return None,
        },
        _ => return None,
    })
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn set_prop_fields(
    kind: &mut ObjKind,
    shape_keys: &mut ShapeKeyData,
    shake: &mut crate::camera_fx::Shake,
    location: &mut Vec3,
    rotation: &mut Vec3,
    scale: &mut Vec3,
    material: &mut Material,
    opacity: &mut f32,
    path: &str,
    v: f32,
) {
    match path {
        "location.0" => return location.x = v,
        "location.1" => return location.y = v,
        "location.2" => return location.z = v,
        "rotation.0" => return rotation.x = v,
        "rotation.1" => return rotation.y = v,
        "rotation.2" => return rotation.z = v,
        "scale.0" => return scale.x = v,
        "scale.1" => return scale.y = v,
        "scale.2" => return scale.z = v,
        "emission" => return material.emission = v,
        "opacity" => return *opacity = v.clamp(0.0, 1.0),
        "metallic" => return material.metallic = v,
        "roughness" => return material.roughness = v,
        crate::camera_fx::KEY_SHAKE_INTENSITY => return shake.intensity = v,
        crate::camera_fx::KEY_SHAKE_SPEED => return shake.speed = v,
        _ => {}
    }
    if let Some(rest) = path.strip_prefix("lp.") {
        if let (Some((i, c)), ObjKind::Lattice(l)) = (lattice_path(rest), kind) {
            if let Some(p) = l.points.get_mut(i) {
                p[c] = v;
            }
        }
        return;
    }
    if let Some(rest) = path.strip_prefix("bone.") {
        let mut it = rest.split('.');
        if let (Some(bs), Some(prop), Some(cs)) = (it.next(), it.next(), it.next()) {
            if let (Ok(b), Ok(c)) = (bs.parse::<usize>(), cs.parse::<usize>()) {
                if c < 3 {
                    if let ObjKind::Armature(a) = kind {
                        if let Some(bone) = a.bones.get_mut(b) {
                            match prop {
                                "location" => bone.loc[c] = v,
                                "rotation" => bone.rot[c] = v,
                                "scale" => bone.scale[c] = v,
                                _ => {}
                            }
                        }
                    }
                }
            }
        }
        return;
    }
    if let Some(rest) = path.strip_prefix("shape.") {
        if let Ok(i) = rest.parse::<usize>() {
            if let Some(k) = shape_keys.keys.get_mut(i) {
                k.value = v;
            }
        }
        return;
    }
    if let Some(rest) = path.strip_prefix("ik.") {
        let mut it = rest.split('.');
        if let (Some(t), Some(p), Some(c)) = (it.next(), it.next(), it.next()) {
            if p == "target" {
                if let (Ok(k), Ok(c)) = (t.parse::<usize>(), c.parse::<usize>()) {
                    if c < 3 {
                        if let ObjKind::Armature(a) = kind {
                            if let Some(chain) = a.ik.get_mut(k) {
                                chain.target[c] = v;
                            }
                        }
                    }
                }
            }
        }
        return;
    }
    let (name, idx) = path.split_once('.').unwrap_or((path, "0"));
    let Ok(i) = idx.parse::<usize>() else { return };
    match name {
        "location" if i < 3 => location[i] = v,
        "rotation" if i < 3 => rotation[i] = v,
        "scale" if i < 3 => scale[i] = v,
        "color" if i < 4 => material.base_color[i] = v,
        "emission" => material.emission = v,
        "opacity" => *opacity = v.clamp(0.0, 1.0),
        "uv" if i < 4 => material.uv_transform[i] = v,
        "metallic" => material.metallic = v,
        "roughness" => material.roughness = v,
        "power" => {
            if let ObjKind::Light(l) = kind {
                l.power = v
            }
        }
        "fov" => {
            if let ObjKind::Camera(c) = kind {
                c.fov_deg = v
            }
        }
        _ => {}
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
    /// App version that last saved this scene (used for pre-upgrade backups).
    #[serde(default)]
    pub saved_by_version: String,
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
    /// Runtime O(1) lookup index from `ObjId` to position in `objects`.
    #[doc(hidden)]
    #[serde(skip)]
    pub id_index: IdIndex,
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
    /// Non-destructive scene-wide `.atlas-fx` rack (Look / PostFX recipes).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fx_rack: Vec<crate::fx_macro::FxInstance>,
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

/// Dense verified `ObjId -> index` table for O(1) scene lookups even after
/// object deletions. Always verified against `objects[pos].id == id`, so
/// external direct mutations to `Scene::objects` stay 100% safe.
#[derive(Clone, Debug, Default)]
pub struct IdIndex {
    slots: Vec<u32>,
}

impl PartialEq for IdIndex {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl IdIndex {
    const MAX_SLOTS: usize = 1_048_576;

    #[inline]
    fn insert(&mut self, id: ObjId, idx: usize) {
        let Ok(uid) = usize::try_from(id) else { return };
        let cap = idx.saturating_mul(4).saturating_add(256).min(Self::MAX_SLOTS);
        if uid >= cap {
            return;
        }
        if uid >= self.slots.len() {
            self.slots.resize(uid + 1, u32::MAX);
        }
        self.slots[uid] = idx as u32;
    }

    fn rebuild(&mut self, objects: &[Object]) {
        self.slots.clear();
        if objects.is_empty() {
            return;
        }
        let cap = objects.len().saturating_mul(4).saturating_add(256).min(Self::MAX_SLOTS);
        let max_id = objects
            .iter()
            .filter_map(|o| usize::try_from(o.id).ok().filter(|&id| id < cap))
            .max();
        let Some(max_id) = max_id else { return };
        self.slots.resize(max_id + 1, u32::MAX);
        for (idx, o) in objects.iter().enumerate() {
            if let Ok(uid) = usize::try_from(o.id) {
                if uid < self.slots.len() {
                    self.slots[uid] = idx as u32;
                }
            }
        }
    }

    #[inline]
    fn get(&self, id: ObjId) -> Option<usize> {
        let uid = usize::try_from(id).ok()?;
        let &pos = self.slots.get(uid)?;
        (pos != u32::MAX).then_some(pos as usize)
    }
}

/// Fast scene geometry summary returned by [`Scene::mesh_stats_fast`],
/// counting objects and existing `ObjKind::Mesh` buffers without tessellating
/// procedural curves, 3D text, or metaballs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SceneStats {
    pub objects: usize,
    pub verts: usize,
    pub faces: usize,
    pub tris: usize,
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
            saved_by_version: String::new(),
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
            id_index: IdIndex::default(),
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
            fx_rack: Vec::new(),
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
        let id_set: std::collections::HashSet<ObjId> = ids.iter().copied().collect();
        let existing_groups: std::collections::HashSet<&str> =
            self.objects.iter().filter(|o| !o.group.is_empty()).map(|o| o.group.as_str()).collect();
        let mut number = 1u64;
        let mut gid = String::new();
        loop {
            gid.clear();
            let _ = std::fmt::Write::write_fmt(&mut gid, format_args!("{number}"));
            if !existing_groups.contains(gid.as_str()) {
                break;
            }
            number += 1;
        }
        let old: std::collections::HashSet<String> = self
            .objects
            .iter()
            .filter(|o| id_set.contains(&o.id) && !o.group.is_empty())
            .map(|o| o.group.clone())
            .collect();
        for o in &mut self.objects {
            if id_set.contains(&o.id) || (!o.group.is_empty() && old.contains(&o.group)) {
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
        let keep = 1.0 - o.reduction.clamp(0.0, 0.95);
        if keep < 1.0 {
            base = crate::decimate::decimate(&base, keep);
        }
        if mods.is_empty() {
            return Some(base);
        }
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

    /// Effective scene [`crate::look::Look`] with enabled scene `fx_rack`
    /// `LookRecipe` instances applied in order.
    pub fn effective_look(&self) -> crate::look::Look {
        let mut look = self.look.clone();
        for fx in &self.fx_rack {
            if fx.enabled {
                fx.apply_fx_to_look(&mut look);
            }
        }
        look
    }

    pub fn evaluated_mesh(&self, id: ObjId, frame: f32) -> Option<Mesh> {
        let o = self.get(id)?;
        if matches!(o.kind, ObjKind::Meta(_)) {
            return Some(self.metaball_mesh(id));
        }
        let eff = if o.has_geometry_fx() { Some(o.effective_modifiers()) } else { None };
        let mods = eff.as_deref().unwrap_or(&o.modifiers);
        self.evaluate_modifiers(id, mods, frame)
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
        let idx = self.objects.len();
        self.objects.push(o);
        self.id_index.insert(id, idx);
        id
    }

    pub fn unique_name(&self, base: &str) -> String {
        if !self.objects.iter().any(|o| o.name == base) {
            return base.to_string();
        }
        first_free_numbered_name(base, self.objects.iter().map(|o| o.name.as_str()), self.objects.len())
    }

    #[inline]
    pub(crate) fn index_of(&self, id: ObjId) -> Option<usize> {
        let len = self.objects.len();
        if len == 0 {
            return None;
        }
        // Fast path 1: contiguous 1-based ids (no deletions before `id`).
        if id > 0 {
            let direct = (id - 1) as usize;
            if direct < len && self.objects[direct].id == id {
                return Some(direct);
            }
        }
        // Fast path 2: verified O(1) dense index table.
        if let Some(pos) = self.id_index.get(id) {
            if pos < len && self.objects[pos].id == id {
                return Some(pos);
            }
        }
        // Fast path 3: `add`/`remove`/`from_json` keep ids strictly ascending.
        if len > 16 {
            if let Ok(idx) = self.objects.binary_search_by_key(&id, |o| o.id) {
                return Some(idx);
            }
        }
        self.objects.iter().position(|o| o.id == id)
    }

    #[inline]
    pub fn get(&self, id: ObjId) -> Option<&Object> {
        self.index_of(id).map(|i| &self.objects[i])
    }

    #[inline]
    pub fn get_mut(&mut self, id: ObjId) -> Option<&mut Object> {
        self.index_of(id).map(|i| &mut self.objects[i])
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
        let Some(o) = self.get(id) else { return Mat4::IDENTITY };
        // Common leaf fast path: unparented object without rig or attachments.
        if o.parent.is_none() && !crate::constraints::has_rig(o) && o.attachments.is_empty() {
            return o.local_matrix();
        }
        self.eval_world_obj(o, &mut Chain { ids: [0; 64], n: 0 })
    }

    fn eval_world(&self, id: ObjId, chain: &mut Chain) -> Mat4 {
        let Some(o) = self.get(id) else { return Mat4::IDENTITY };
        self.eval_world_obj(o, chain)
    }

    fn eval_world_obj(&self, o: &Object, chain: &mut Chain) -> Mat4 {
        if !chain.push(o.id) {
            return Mat4::IDENTITY; // broken parent cycle
        }
        let mut m = match o.parent {
            Some(p) => self.eval_world(p, chain) * o.local_matrix(),
            None => o.local_matrix(),
        };
        if crate::constraints::has_rig(o) {
            let fps = self.fps.max(1) as f32;
            m = crate::constraints::apply(o, m, self.clock.frame, fps, |t| {
                if chain.ids[..chain.n].contains(&t) {
                    return None;
                }
                let to = self.get(t)?;
                Some(self.eval_world_obj(to, chain))
            });
        }
        if !o.attachments.is_empty() {
            if let Some(event) = o.attachments.iter().filter(|e| e.frame <= self.clock.frame).max_by(|a, b| a.frame.total_cmp(&b.frame)) {
                m = if let Some(target) = event.target {
                    if !chain.ids[..chain.n].contains(&target) {
                        if let Some(to) = self.get(target) {
                            let mut anchor = self.eval_world_obj(to, chain);
                            if let Some(bone) = &event.bone {
                                if let Some(arm) = to.armature() {
                                    if let Some(index) = arm.bones.iter().position(|b| &b.name == bone) {
                                        anchor *= arm.solved_globals()[index];
                                    }
                                }
                            }
                            anchor * event.offset
                        } else {
                            event.offset
                        }
                    } else { m }
                } else { event.offset };
            }
        }
        chain.n -= 1;
        m
    }

    /// World matrix from the object's own transform and parents only,
    /// without its Follow / Look At / shake.
    pub fn base_world_matrix(&self, id: ObjId) -> Mat4 {
        let Some(o) = self.get(id) else { return Mat4::IDENTITY };
        match o.parent {
            Some(p) => self.world_matrix(p) * o.local_matrix(),
            None => o.local_matrix(),
        }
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
                            m.cache_key().hash(h);
                            // Target's own modifiers can change its shape too.
                            to.modifiers.len().hash(h);
                            for md in &to.modifiers {
                                md.hash_state(h);
                            }
                        }
                        ObjKind::Lattice(l) => {
                            l.res.hash(h);
                            for p in &l.points {
                                hash_vec3(h, *p);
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
                    if let ObjKind::Meta(mb) = &bo.kind {
                        hash_metaball(h, mb);
                    }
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

    /// Join surface objects (`others`) into mesh object `target` at `frame`.
    ///
    /// Each joined object's evaluated geometry is transformed into `target`'s
    /// local space, its materials are merged into `target.extra_materials`
    /// (deduplicating identical materials), and `target`'s `face_materials`
    /// are updated so secondary materials survive the join. Joined objects are
    /// removed from the scene. Returns how many objects were joined.
    pub fn join(&mut self, target: ObjId, others: &[ObjId], frame: f32) -> usize {
        if self.get(target).and_then(|o| o.mesh()).is_none() {
            return 0;
        }
        let inv = self.world_matrix(target).inverse();
        if !inv.is_finite() {
            return 0;
        }
        let mut joined_ids: Vec<ObjId> = Vec::new();
        let mut parts: Vec<(Mesh, Vec<Material>)> = Vec::new();
        for &id in others {
            if id == target || joined_ids.contains(&id) {
                continue;
            }
            let Some(other) = self.get(id) else { continue };
            if !other.has_surface() {
                continue;
            }
            let Some(mut m) = self.evaluated(id, frame) else { continue };
            m.transform(inv * self.world_matrix(id));
            let mut src_mats = Vec::with_capacity(other.material_slot_count());
            src_mats.push(other.material.clone());
            src_mats.extend(other.extra_materials.iter().cloned());
            joined_ids.push(id);
            parts.push((m, src_mats));
        }
        if joined_ids.is_empty() {
            return 0;
        }
        if let Some(target_obj) = self.get_mut(target) {
            // Ensure target has a private mesh copy before mutating.
            for (part_mesh, src_mats) in &parts {
                let mut slot_remap: Vec<Option<u16>> = vec![None; src_mats.len().max(1)];
                let mut any_nonzero = false;
                for fi in 0..part_mesh.faces.len() {
                    let raw = part_mesh.face_material(fi) as usize;
                    let idx = if raw < src_mats.len() { raw } else { 0 };
                    let dst = match slot_remap[idx] {
                        Some(s) => s,
                        None => {
                            let s = target_obj.find_or_add_material_slot(&src_mats[idx]);
                            slot_remap[idx] = Some(s);
                            s
                        }
                    };
                    if dst != 0 {
                        any_nonzero = true;
                    }
                }
                if let Some(tm) = target_obj.mesh_mut() {
                    let old_nf = tm.faces.len();
                    tm.append(part_mesh);
                    if tm.has_face_materials() || any_nonzero {
                        tm.face_materials.resize(old_nf, 0);
                        tm.face_materials.reserve(part_mesh.faces.len());
                        for fi in 0..part_mesh.faces.len() {
                            let raw = part_mesh.face_material(fi) as usize;
                            let idx = if raw < src_mats.len() { raw } else { 0 };
                            tm.face_materials.push(slot_remap[idx].unwrap_or(0));
                        }
                        tm.compact_face_materials();
                    }
                }
            }
        }
        self.remove(&joined_ids);
        joined_ids.len()
    }

    pub fn remove(&mut self, ids: &[ObjId]) {
        if ids.is_empty() {
            return;
        }
        let id_set: Option<std::collections::HashSet<ObjId>> =
            (ids.len() > 8).then(|| ids.iter().copied().collect());
        let has = |id: ObjId| match &id_set {
            Some(set) => set.contains(&id),
            None => ids.contains(&id),
        };
        // Children keep their world transform (single pass to collect all affected kids).
        let kids: Vec<ObjId> = self
            .objects
            .iter()
            .filter(|o| o.parent.is_some_and(&has))
            .map(|o| o.id)
            .collect();
        for k in kids {
            let w = self.world_matrix(k);
            if let Some(o) = self.get_mut(k) {
                o.parent = None;
                o.set_local_matrix(w);
            }
        }
        self.objects.retain(|o| !has(o.id));
        for o in &mut self.objects {
            if o.look_at.is_some_and(&has) {
                o.look_at = None;
            }
            if o.follow.is_some_and(|f| has(f.target)) {
                o.follow = None;
            }
        }
        if self.active_camera.is_some_and(&has) {
            self.active_camera = self.objects.iter().find(|o| matches!(o.kind, ObjKind::Camera(_))).map(|o| o.id);
        }
        self.id_index.rebuild(&self.objects);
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
        let copy_paths: Vec<Vec<String>> = copies
            .iter()
            .map(|copy| {
                let Some(src) = sampling.get(copy.id) else { return Vec::new() };
                let mut paths: Vec<String> = src.action.curves.keys().cloned().collect();
                if let Some(arm) = src.armature() {
                    for bone in 0..arm.bones.len() {
                        for prop in ["location", "rotation", "scale"] {
                            for axis in 0..3 {
                                paths.push(format!("bone.{bone}.{prop}.{axis}"));
                            }
                        }
                    }
                }
                paths
            })
            .collect();
        for frame in 0..=last.ceil() as i32 {
            let sampled = sampling.sample_animation(frame as f32);
            for (copy, paths) in copies.iter_mut().zip(&copy_paths) {
                let object = sampled.get(copy.id)?;
                for path in paths {
                    if let Some(value) = object.get_prop(path) {
                        copy.action.curves.entry(path.clone()).or_default().insert(frame as f32, value, Interp::Linear);
                    }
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
        let actions = &self.actions;
        for o in &mut self.objects {
            // Restore the authored pose before every sample, including outside strips.
            if !o.nla_base.is_empty() {
                for (path, &value) in &o.nla_base {
                    set_prop_fields(
                        &mut o.kind,
                        &mut o.shape_keys,
                        &mut o.shake,
                        &mut o.location,
                        &mut o.rotation,
                        &mut o.scale,
                        &mut o.material,
                        &mut o.opacity,
                        path,
                        value,
                    );
                }
                if o.strips.is_empty() {
                    o.nla_base.clear();
                }
            }
            o.apply_animation(frame);
            if !o.strips.is_empty() {
                for strip in &o.strips {
                    let Some(action) = actions.iter().find(|a| a.name == strip.action) else { continue };
                    let Some((time, weight)) = strip.sample(action, frame) else { continue };
                    for (raw_path, curve) in &action.animation.curves {
                        let Some(value) = curve.eval(time) else { continue };
                        let blend = |base: f32| {
                            if strip.additive {
                                base + (value - curve.eval(0.).unwrap_or(value)) * weight
                            } else {
                                base + (value - base) * weight
                            }
                        };
                        if let Some(rest) = raw_path.strip_prefix("bone.") {
                            if !action.bone_names.is_empty() {
                                let mut it = rest.split('.');
                                let (Some(idx_s), Some(prop), Some(axis_s)) = (it.next(), it.next(), it.next()) else { continue };
                                let (Ok(idx), Ok(c)) = (idx_s.parse::<usize>(), axis_s.parse::<usize>()) else { continue };
                                if c >= 3 { continue; }
                                let Some(bname) = action.bone_names.get(idx) else { continue };
                                if let ObjKind::Armature(arm) = &mut o.kind {
                                    if let Some(bone) = arm.bones.iter_mut().find(|b| &b.name == bname) {
                                        match prop {
                                            "location" => bone.loc[c] = blend(bone.loc[c]),
                                            "rotation" => bone.rot[c] = blend(bone.rot[c]),
                                            "scale" => bone.scale[c] = blend(bone.scale[c]),
                                            _ => {}
                                        }
                                    }
                                }
                                continue;
                            }
                        }
                        if let Some(idx_s) = raw_path.strip_prefix("shape.") {
                            if !action.shape_names.is_empty() {
                                let Ok(idx) = idx_s.parse::<usize>() else { continue };
                                let Some(sname) = action.shape_names.get(idx) else { continue };
                                if let Some(key) = o.shape_keys.keys.iter_mut().find(|k| &k.name == sname) {
                                    key.value = blend(key.value);
                                }
                                continue;
                            }
                        }
                        let Some(base) = get_prop_fields(
                            &o.kind,
                            &o.shape_keys,
                            &o.shake,
                            &o.location,
                            &o.rotation,
                            &o.scale,
                            &o.material,
                            o.opacity,
                            raw_path,
                        ) else { continue };
                        set_prop_fields(
                            &mut o.kind,
                            &mut o.shape_keys,
                            &mut o.shake,
                            &mut o.location,
                            &mut o.rotation,
                            &mut o.scale,
                            &mut o.material,
                            &mut o.opacity,
                            raw_path,
                            blend(base),
                        );
                    }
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
        let eff_mods = if o.has_geometry_fx() { Some(o.effective_modifiers()) } else { None };
        let mods_slice: &[Modifier] = eff_mods.as_deref().unwrap_or(&o.modifiers);
        Some(if mods_slice.is_empty() {
            m
        } else {
            let path = vec![id];
            let t = |target| if target == id { None } else { self.target_data(target) };
            modifiers::evaluate_with(&m, mods_slice, frame,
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

    /// Fast O(N) scene counts: counts every object and sums vertices, faces,
    /// and triangles of existing `ObjKind::Mesh` objects without calling
    /// [`Object::generated_mesh`] (never re-tessellating Curves, Text, or Metaballs).
    pub fn mesh_stats_fast(&self) -> SceneStats {
        let mut stats = SceneStats {
            objects: self.objects.len(),
            verts: 0,
            faces: 0,
            tris: 0,
        };
        for o in &self.objects {
            if let ObjKind::Mesh(m) = &o.kind {
                let mesh = m.get();
                stats.verts += mesh.verts.len();
                stats.faces += mesh.faces.len();
                stats.tris += mesh.tri_count();
            }
        }
        stats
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
        first_free_numbered_name(base, self.collections.iter().map(|c| c.name.as_str()), self.collections.len())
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
        if o.collection.is_empty() || !self.collections.iter().any(|c| !c.visible || c.excluded) {
            return true;
        }
        let mut cur = Some(o.collection.as_str());
        let mut guard = 0;
        while let Some(cname) = cur {
            if let Some(col) = self.collection(cname) {
                if col.excluded || !col.visible {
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

    pub fn is_obj_rendered(&self, o: &Object) -> bool {
        if !o.render {
            return false;
        }
        if o.collection.is_empty() || !self.collections.iter().any(|c| !c.render || c.excluded) {
            return true;
        }
        let mut cur = Some(o.collection.as_str());
        let mut guard = 0;
        while let Some(cname) = cur {
            if let Some(col) = self.collection(cname) {
                if col.excluded || !col.render {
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
        let Some(root_idx) = self.index_of(id) else {
            return Vec::new();
        };
        let n = self.objects.len();
        let mut first_child = vec![u32::MAX; n];
        let mut next_sib = vec![u32::MAX; n];
        for i in (0..n).rev() {
            if let Some(p) = self.objects[i].parent {
                if let Some(pi) = self.index_of(p) {
                    next_sib[i] = first_child[pi];
                    first_child[pi] = i as u32;
                }
            }
        }
        if first_child[root_idx] == u32::MAX {
            return Vec::new();
        }
        let mut seen = vec![false; n];
        seen[root_idx] = true;
        let mut queue = Vec::new();
        let mut out = Vec::new();
        let mut c = first_child[root_idx];
        while c != u32::MAX && out.len() < 100_000 {
            let ci = c as usize;
            if !seen[ci] {
                seen[ci] = true;
                queue.push(ci);
                out.push(self.objects[ci].id);
            }
            c = next_sib[ci];
        }
        let mut head = 0;
        while head < queue.len() && out.len() < 100_000 {
            let cur = queue[head];
            head += 1;
            let mut c = first_child[cur];
            while c != u32::MAX && out.len() < 100_000 {
                let ci = c as usize;
                if !seen[ci] {
                    seen[ci] = true;
                    queue.push(ci);
                    out.push(self.objects[ci].id);
                }
                c = next_sib[ci];
            }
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

    /// Encode the scene into the hybrid binary `.atlas` v2 container format.
    pub fn to_bytes_v2(&self) -> Result<Vec<u8>, String> {
        crate::atlas_v2::encode_scene_v2(self)
    }

    /// Encode the scene into `.atlas` v2, reusing pre-compressed binary chunks
    /// from `cache` for unmodified `Arc`-shared meshes, textures, skins, shapes
    /// and simulation caches.
    pub fn to_bytes_v2_cached(&self, cache: &mut crate::atlas_v2::SaveCache) -> Result<Vec<u8>, String> {
        crate::atlas_v2::encode_scene_v2_cached(self, cache)
    }

    /// Load a scene transparently from either `.atlas` v2 binary bytes or
    /// legacy `.atlas` v1 UTF-8 JSON bytes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        if crate::atlas_v2::is_v2_bytes(bytes) {
            return crate::atlas_v2::decode_scene_v2(bytes);
        }
        if bytes.starts_with(b"ATLS") {
            return Err("unsupported binary .atlas container version".to_string());
        }
        let s = std::str::from_utf8(bytes).map_err(|e| format!("invalid UTF-8 scene data: {e}"))?;
        Self::from_json(s)
    }

    pub(crate) fn finalize_v2_loaded(&mut self) -> Result<(), String> {
        if self.version > FILE_VERSION {
            return Err(format!("file version {} is newer than this app ({FILE_VERSION})", self.version));
        }
        self.version = FILE_VERSION;
        self.render_queue.reset_stale();
        self.next_id = self.next_id.max(self.objects.iter().map(|o| o.id.saturating_add(1)).max().unwrap_or(1));
        for o in &mut self.objects {
            if let Some(m) = o.mesh() {
                let uvs_ragged = !m.uvs.is_empty()
                    && (m.uvs.len() != m.faces.len()
                        || m.uvs.iter().zip(&m.faces).any(|(u, f)| u.len() != f.len())
                        || m.uvs.iter().all(Vec::is_empty));
                let mask_bad = !m.sculpt_mask.is_empty() && m.sculpt_mask.len() != m.verts.len();
                let vcol_bad = !m.vcolors.is_empty() && m.vcolors.len() != m.verts.len();
                let fm_bad = !m.face_materials.is_empty() && m.face_materials.len() != m.faces.len();
                if uvs_ragged || mask_bad || vcol_bad || fm_bad {
                    if let Some(mm) = o.mesh_mut() {
                        mm.fix_layers();
                        if !mm.face_materials.is_empty() && mm.face_materials.len() != mm.faces.len() {
                            mm.face_materials.resize(mm.faces.len(), 0);
                            mm.compact_face_materials();
                        }
                    }
                }
            }
        }
        for o in &self.objects {
            if !o.collection.is_empty() && !self.collections.iter().any(|c| c.name == o.collection) {
                self.collections.push(Collection::new(&o.collection));
            }
        }
        self.id_index.rebuild(&self.objects);
        Ok(())
    }

    /// Relink missing file-backed texture paths by matching their FNV-1a `content_hash`
    /// against image files discovered recursively inside `dir` (`B_T26`).
    /// Returns the number of texture slots successfully relinked.
    pub fn relink_textures_in_dir(&mut self, dir: &std::path::Path) -> usize {
        use std::collections::HashMap;
        use std::path::{Path, PathBuf};

        fn collect_image_hashes(
            root: &Path,
            depth: usize,
            budget: &mut usize,
            out: &mut HashMap<u64, PathBuf>,
        ) {
            if depth > 8 || *budget == 0 {
                return;
            }
            let Ok(entries) = std::fs::read_dir(root) else {
                return;
            };
            for entry in entries.flatten() {
                if *budget == 0 {
                    break;
                }
                let Ok(ft) = entry.file_type() else { continue };
                if ft.is_symlink() {
                    continue;
                }
                let path = entry.path();
                if ft.is_dir() {
                    collect_image_hashes(&path, depth + 1, budget, out);
                } else if ft.is_file() {
                    let is_img = path
                        .extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| {
                            matches!(
                                e.to_ascii_lowercase().as_str(),
                                "png" | "jpg" | "jpeg" | "hdr" | "webp" | "bmp" | "tga"
                            )
                        });
                    if !is_img {
                        continue;
                    }
                    *budget = budget.saturating_sub(1);
                    if let Ok(bytes) = std::fs::read(&path) {
                        let h = crate::atlas_v2::fnv1a_64(&bytes);
                        out.entry(h).or_insert(path);
                    }
                }
            }
        }

        // Only scan the directory if at least one slot actually needs relinking.
        let needs_relink = |slot: &crate::texture::TextureSlot| -> bool {
            !slot.path.is_empty()
                && slot.content_hash != 0
                && !Path::new(&slot.path).exists()
        };

        let mut any_needed = needs_relink(&self.look.panorama);
        if !any_needed {
            'scan: for o in &self.objects {
                for mat in std::iter::once(&o.material).chain(o.extra_materials.iter()) {
                    for slot in [
                        &mat.base_tex,
                        &mat.normal_tex,
                        &mat.emit_tex,
                        &mat.rough_tex,
                        &mat.metal_tex,
                        &mat.ao_tex,
                        &mat.height_tex,
                    ] {
                        if needs_relink(slot) {
                            any_needed = true;
                            break 'scan;
                        }
                    }
                }
            }
        }
        if !any_needed {
            return 0;
        }

        let mut index: HashMap<u64, PathBuf> = HashMap::new();
        let mut budget = 4096usize;
        collect_image_hashes(dir, 0, &mut budget, &mut index);
        if index.is_empty() {
            return 0;
        }

        let mut relinked = 0usize;
        let try_relink = |slot: &mut crate::texture::TextureSlot, relinked: &mut usize| {
            if !slot.path.is_empty()
                && slot.content_hash != 0
                && !Path::new(&slot.path).exists()
            {
                if let Some(found) = index.get(&slot.content_hash) {
                    slot.path = found.to_string_lossy().into_owned();
                    *relinked += 1;
                }
            }
        };

        try_relink(&mut self.look.panorama, &mut relinked);
        for o in &mut self.objects {
            for mat in std::iter::once(&mut o.material).chain(o.extra_materials.iter_mut()) {
                for slot in [
                    &mut mat.base_tex,
                    &mut mat.normal_tex,
                    &mut mat.emit_tex,
                    &mut mat.rough_tex,
                    &mut mat.metal_tex,
                    &mut mat.ao_tex,
                    &mut mat.height_tex,
                ] {
                    try_relink(slot, &mut relinked);
                }
            }
        }
        relinked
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
                if !m.face_materials.is_empty() && m.face_materials.len() != m.faces.len() {
                    m.face_materials.resize(m.faces.len(), 0);
                    m.compact_face_materials();
                }
            }
        }
        for o in &sc.objects {
            if !o.collection.is_empty() && !sc.collections.iter().any(|c| c.name == o.collection) {
                sc.collections.push(Collection::new(&o.collection));
            }
        }
        sc.id_index.rebuild(&sc.objects);
        Ok(sc)
    }
}

/// Finds the smallest unused `{stem}.{i:03}` (`i >= 1`) in a single O(N) pass
/// via the pigeonhole principle (at most `count` numbers can be taken in `1..=count+1`).
fn first_free_numbered_name<'a>(base: &str, existing: impl Iterator<Item = &'a str>, count: usize) -> String {
    let stem = match base.rsplit_once('.') {
        Some((s, n)) if n.len() == 3 && n.bytes().all(|b| b.is_ascii_digit()) => s,
        _ => base,
    };
    let limit = count + 2;
    let mut used = vec![false; limit];
    for name in existing {
        if let Some(rest) = name.strip_prefix(stem).and_then(|s| s.strip_prefix('.')) {
            if rest.len() >= 3 && rest.bytes().all(|b| b.is_ascii_digit()) {
                if let Ok(num) = rest.parse::<usize>() {
                    let canonical = if num < 1000 { rest.len() == 3 } else { !rest.starts_with('0') };
                    if canonical && num >= 1 && num < limit {
                        used[num] = true;
                    }
                }
            }
        }
    }
    let idx = (1..limit).find(|&i| !used[i]).unwrap();
    format!("{stem}.{idx:03}")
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

    #[test]
    fn id_index_survives_deletions_and_direct_vec_mutations() {
        let mut s = Scene::default();
        let mut ids = Vec::new();
        for i in 0..40 {
            let mut o = Object::new(0, "Cube", ObjKind::Empty);
            o.location.x = i as f32;
            ids.push(s.add(o));
        }
        assert_eq!(s.get(ids[0]).unwrap().name, "Cube");
        assert_eq!(s.get(ids[1]).unwrap().name, "Cube.001");
        assert_eq!(s.get(ids[39]).unwrap().name, "Cube.039");

        // Remove a gap of objects and verify O(1) lookup + unique_name gap reuse.
        s.remove(&[ids[2], ids[10], ids[11]]);
        assert!(s.get(ids[2]).is_none());
        assert_eq!(s.get(ids[39]).unwrap().location.x, 39.0);
        let reused = s.add(Object::new(0, "Cube", ObjKind::Empty));
        assert_eq!(s.get(reused).unwrap().name, "Cube.002");

        // Direct external mutation of `scene.objects` must still resolve accurately.
        s.objects.retain(|o| o.id != ids[5]);
        assert!(s.get(ids[5]).is_none());
        assert_eq!(s.get(ids[6]).unwrap().location.x, 6.0);
        let manual = Object::new(999, "Manual", ObjKind::Empty);
        s.objects.push(manual);
        assert_eq!(s.get(999).unwrap().name, "Manual");
        s.objects.swap(0, 10);
        assert_eq!(s.get(ids[0]).unwrap().location.x, 0.0);
    }

    #[test]
    fn object_material_slots_add_remove_and_remap() {
        let mut obj = Object::new(1, "Multi", ObjKind::Mesh(MeshRef::new(crate::primitives::cube(2.0))));
        let red = Material { base_color: [1.0, 0.0, 0.0, 1.0], metallic: 0.1, ..Default::default() };
        let green = Material { base_color: [0.0, 1.0, 0.0, 1.0], metallic: 0.5, ..Default::default() };
        let blue = Material { base_color: [0.0, 0.0, 1.0, 1.0], metallic: 0.9, ..Default::default() };
        obj.material = red.clone();
        assert_eq!(obj.material_slot_count(), 1);
        assert_eq!(obj.material_at(0), &red);
        assert_eq!(obj.material_at(99), &red); // out-of-bounds falls back to slot 0

        let s1 = obj.add_material_slot(green.clone());
        let s2 = obj.add_material_slot(blue.clone());
        assert_eq!((s1, s2), (1, 2));
        assert_eq!(obj.material_slot_count(), 3);
        assert_eq!(obj.material_at(1), &green);
        assert_eq!(obj.material_at(2), &blue);
        assert_eq!(obj.find_or_add_material_slot(&green), 1);
        assert_eq!(obj.find_or_add_material_slot(&red), 0);

        // Assign faces: [0, 1, 1, 2, 2, 0]
        obj.mesh_mut().unwrap().assign_material_to_faces(&[1, 2], 1);
        obj.mesh_mut().unwrap().assign_material_to_faces(&[3, 4], 2);
        assert_eq!(obj.mesh().unwrap().face_materials, vec![0, 1, 1, 2, 2, 0]);

        // Removing slot 0 is refused.
        assert!(!obj.remove_material_slot(0));
        assert!(!obj.remove_material_slot(5));

        // Removing slot 1 remaps slot 1 -> 0 and shifts slot 2 -> 1.
        assert!(obj.remove_material_slot(1));
        assert_eq!(obj.material_slot_count(), 2);
        assert_eq!(obj.material_at(1), &blue);
        assert_eq!(obj.mesh().unwrap().face_materials, vec![0, 0, 0, 1, 1, 0]);

        // Removing the last extra slot compacts face_materials back to empty.
        assert!(obj.remove_material_slot(1));
        assert_eq!(obj.material_slot_count(), 1);
        assert!(!obj.mesh().unwrap().has_face_materials());
    }

    #[test]
    fn multi_material_scene_roundtrip_and_legacy_json_compat() {
        let mut s = Scene::default();
        let mut obj = Object::new(0, "PaintedCube", ObjKind::Mesh(MeshRef::new(crate::primitives::cube(2.0))));
        let red = Material { base_color: [0.9, 0.1, 0.1, 1.0], roughness: 0.2, ..Default::default() };
        let gold = Material { base_color: [1.0, 0.8, 0.2, 1.0], metallic: 1.0, roughness: 0.15, ..Default::default() };
        obj.material = red.clone();
        let s1 = obj.add_material_slot(gold.clone());
        obj.mesh_mut().unwrap().assign_material_to_faces(&[0, 2, 4], s1);
        let id = s.add(obj);

        let json = s.to_json();
        let back = Scene::from_json(&json).unwrap();
        let b_obj = back.get(id).unwrap();
        assert_eq!(b_obj.material, red);
        assert_eq!(b_obj.extra_materials, vec![gold]);
        assert_eq!(b_obj.mesh().unwrap().face_materials, vec![1, 0, 1, 0, 1, 0]);
        assert_eq!(back, s);

        // Legacy JSON with neither `extra_materials` nor `face_materials` still loads cleanly.
        let mut v: serde_json::Value = serde_json::from_str(&json).unwrap();
        v["objects"][0].as_object_mut().unwrap().remove("extra_materials");
        v["objects"][0]["kind"]["Mesh"].as_object_mut().unwrap().remove("face_materials");
        let legacy = Scene::from_json(&v.to_string()).unwrap();
        let l_obj = legacy.get(id).unwrap();
        assert!(l_obj.extra_materials.is_empty());
        assert!(!l_obj.mesh().unwrap().has_face_materials());
        assert_eq!(l_obj.material_slot_count(), 1);
    }

    #[test]
    fn scene_join_preserves_and_deduplicates_materials() {
        let mut s = Scene::default();
        let red = Material { base_color: [1.0, 0.0, 0.0, 1.0], ..Default::default() };
        let blue = Material { base_color: [0.0, 0.0, 1.0, 1.0], metallic: 0.8, ..Default::default() };
        let green = Material { base_color: [0.0, 1.0, 0.0, 1.0], roughness: 0.2, ..Default::default() };

        let mut a = Object::new(0, "A", ObjKind::Mesh(MeshRef::new(crate::primitives::cube(1.0))));
        a.material = red.clone();
        let aid = s.add(a);

        // B already has two slots: blue (slot 0) and green (slot 1).
        let mut b = Object::new(0, "B", ObjKind::Mesh(MeshRef::new(crate::primitives::cube(1.0))));
        b.location = Vec3::new(3.0, 0.0, 0.0);
        b.material = blue.clone();
        let bs1 = b.add_material_slot(green.clone());
        b.mesh_mut().unwrap().assign_material_to_faces(&[3, 4, 5], bs1);
        let bid = s.add(b);

        // C shares red with A (must deduplicate to slot 0, not add another slot).
        let mut c = Object::new(0, "C", ObjKind::Mesh(MeshRef::new(crate::primitives::cube(1.0))));
        c.location = Vec3::new(6.0, 0.0, 0.0);
        c.material = red.clone();
        let cid = s.add(c);

        assert_eq!(s.join(aid, &[bid, cid], 1.0), 2);
        assert_eq!(s.objects.len(), 1);
        let joined = s.get(aid).unwrap();
        assert_eq!(joined.material_slot_count(), 3);
        assert_eq!(joined.material_at(0), &red);
        assert_eq!(joined.material_at(1), &blue);
        assert_eq!(joined.material_at(2), &green);
        let jm = joined.mesh().unwrap();
        assert_eq!(jm.faces.len(), 18);
        assert_eq!(jm.face_materials, vec![0, 0, 0, 0, 0, 0, 1, 1, 1, 2, 2, 2, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn mesh_stats_fast_counts_meshes_without_tessellating_procedural_objects() {
        let empty = Scene::default();
        assert_eq!(
            empty.mesh_stats_fast(),
            SceneStats { objects: 0, verts: 0, faces: 0, tris: 0 }
        );

        // Startup scene has 1 Cube (8 verts, 6 quad faces, 12 tris), 1 Light, 1 Camera.
        let mut s = Scene::startup();
        let st0 = s.mesh_stats_fast();
        assert_eq!(st0, SceneStats { objects: 3, verts: 8, faces: 6, tris: 12 });
        assert_eq!((st0.verts, st0.faces, st0.tris), s.stats());

        // Add another mesh (plane: 4 verts, 1 quad face, 2 tris).
        s.add(Object::new(0, "Plane", ObjKind::Mesh(MeshRef::new(crate::primitives::plane(2.0)))));
        assert_eq!(
            s.mesh_stats_fast(),
            SceneStats { objects: 4, verts: 12, faces: 7, tris: 14 }
        );

        // Add heavy procedural Text, high-res Curve, and Metaball objects:
        // `mesh_stats_fast` counts them in `objects` WITHOUT tessellating them!
        let mut hi_curve = crate::curve::CurveData::circle();
        hi_curve.resolution = 64;
        hi_curve.sides = 32;
        s.add(Object::new(0, "HiCurve", ObjKind::Curve(hi_curve)));
        s.add(Object::new(
            0,
            "LongText",
            ObjKind::Text(TextData { text: "ATLAS 3D BENCHMARK TEXT".into(), size: 1.0, depth: 0.2 }),
        ));
        s.add(Object::new(0, "Blob", ObjKind::Meta(Metaball::default())));

        let fast = s.mesh_stats_fast();
        assert_eq!(fast, SceneStats { objects: 7, verts: 12, faces: 7, tris: 14 });
        let (full_v, full_f, full_t) = s.stats();
        assert!(full_v > fast.verts && full_f > fast.faces && full_t > fast.tris);

        // Benchmark: 200 calls to mesh_stats_fast vs 5 calls to stats().
        let t_fast = std::time::Instant::now();
        for _ in 0..200 {
            let r = s.mesh_stats_fast();
            assert_eq!(r.objects, 7);
        }
        let fast_us = t_fast.elapsed().as_secs_f64() / 200.0 * 1e6;

        let t_slow = std::time::Instant::now();
        for _ in 0..5 {
            let (v, _, _) = s.stats();
            assert!(v > 12);
        }
        let slow_us = t_slow.elapsed().as_secs_f64() / 5.0 * 1e6;
        eprintln!(
            "[bench mesh_stats_fast vs stats] fast={fast_us:.2}us/call, slow={slow_us:.1}us/call, speedup={:.1}x",
            slow_us / fast_us.max(1e-6)
        );
        assert!(slow_us > fast_us * 5.0);
    }

    #[test]
    fn hash_object_eval_state_deterministic_and_sensitive() {
        use std::collections::hash_map::DefaultHasher;
        let eval_hash = |o: &Object| -> u64 {
            let mut h = DefaultHasher::new();
            o.hash_object_eval_state(&mut h);
            h.finish()
        };

        // Determinism on Mesh object + modifier sensitivity + reduction.
        let mut obj = Object::new(1, "Cube", ObjKind::Mesh(MeshRef::new(crate::primitives::cube(2.0))));
        let h0 = eval_hash(&obj);
        assert_eq!(h0, eval_hash(&obj));

        obj.reduction = 0.25;
        let h_red = eval_hash(&obj);
        assert_ne!(h0, h_red);
        obj.reduction = 0.0;
        assert_eq!(h0, eval_hash(&obj));

        obj.modifiers.push(Modifier {
            kind: crate::modifiers::ModKind::Solidify { thickness: 0.1 },
            enabled: true,
        });
        let h_mod1 = eval_hash(&obj);
        assert_ne!(h0, h_mod1);
        obj.modifiers[0].kind = crate::modifiers::ModKind::Solidify { thickness: 0.25 };
        assert_ne!(h_mod1, eval_hash(&obj));
        obj.modifiers.clear();

        // CurveData changes update the hash.
        let mut curve_obj = Object::new(2, "Curve", ObjKind::Curve(crate::curve::CurveData::bezier()));
        let hc0 = eval_hash(&curve_obj);
        assert_eq!(hc0, eval_hash(&curve_obj));
        if let ObjKind::Curve(ref mut c) = curve_obj.kind {
            c.radius = 0.2;
        }
        let hc1 = eval_hash(&curve_obj);
        assert_ne!(hc0, hc1);
        if let ObjKind::Curve(ref mut c) = curve_obj.kind {
            c.points[0].z += 0.5;
        }
        assert_ne!(hc1, eval_hash(&curve_obj));

        // TextData changes update the hash.
        let mut text_obj = Object::new(3, "Text", ObjKind::Text(TextData::default()));
        let ht0 = eval_hash(&text_obj);
        if let ObjKind::Text(ref mut t) = text_obj.kind {
            t.text = "Hello".into();
        }
        let ht1 = eval_hash(&text_obj);
        assert_ne!(ht0, ht1);
        if let ObjKind::Text(ref mut t) = text_obj.kind {
            t.depth = 0.5;
        }
        assert_ne!(ht1, eval_hash(&text_obj));

        // Metaball changes update the hash.
        let mut meta_obj = Object::new(4, "Ball", ObjKind::Meta(Metaball::default()));
        let hm0 = eval_hash(&meta_obj);
        if let ObjKind::Meta(ref mut m) = meta_obj.kind {
            m.stiffness = 2.0;
        }
        assert_ne!(hm0, eval_hash(&meta_obj));

        // ClothSim & WorldPiece changes update the hash.
        let mut sim_obj = obj.clone();
        let hs0 = eval_hash(&sim_obj);
        sim_obj.sim.cloth = Some(crate::secondary::Cloth::default());
        let hs1 = eval_hash(&sim_obj);
        assert_ne!(hs0, hs1);
        sim_obj.sim.cloth.as_mut().unwrap().stiffness = 0.4;
        assert_ne!(hs1, eval_hash(&sim_obj));

        let mut world_obj = obj.clone();
        let hw0 = eval_hash(&world_obj);
        world_obj.world = Some(crate::world::WorldPiece::Water(crate::world::WaterParams::default()));
        let hw1 = eval_hash(&world_obj);
        assert_ne!(hw0, hw1);
        if let Some(crate::world::WorldPiece::Water(ref mut w)) = world_obj.world {
            w.speed = 2.5;
        }
        assert_ne!(hw1, eval_hash(&world_obj));

        // ShapeKeyData changes update the hash.
        let mut sk_obj = obj.clone();
        let basis = sk_obj.mesh().unwrap().verts.clone();
        sk_obj.shape_keys.basis = basis.into();
        sk_obj.shape_keys.capture(&[Vec3::Z; 8], "Lift".into());
        let hsk0 = eval_hash(&sk_obj);
        sk_obj.shape_keys.keys[0].value = 0.35;
        assert_ne!(hsk0, eval_hash(&sk_obj));

        // Skin changes (armature id, inverse_bind, and Shared::ptr_eq CoW mutation of weights).
        let mut skin_obj = obj.clone();
        let mut wmap = std::collections::BTreeMap::new();
        wmap.insert("Root".to_string(), vec![1.0; 8]);
        skin_obj.skin = Some(Skin { armature: 10, inverse_bind: Vec::new(), weights: wmap.into() });
        let snapshot = skin_obj.clone(); // keeps Shared refcount == 2 (like undo history)
        let hskin0 = eval_hash(&skin_obj);
        assert_eq!(hskin0, eval_hash(&snapshot));

        // Copy-on-write edit of Skin.weights allocates a new Arc -> O(1) pointer identity changes hash.
        skin_obj.skin.as_mut().unwrap().weights.get_mut("Root").unwrap()[0] = 0.5;
        assert!(!crate::shared::Shared::ptr_eq(
            &skin_obj.skin.as_ref().unwrap().weights,
            &snapshot.skin.as_ref().unwrap().weights
        ));
        let hskin1 = eval_hash(&skin_obj);
        assert_ne!(hskin0, hskin1);

        // Changing armature id also changes the hash.
        skin_obj.skin.as_mut().unwrap().armature = 20;
        assert_ne!(hskin1, eval_hash(&skin_obj));
    }

    #[test]
    fn scene_bytes_v1_and_v2_api_roundtrip() {
        let mut s = Scene::startup();
        s.objects[0].key_props(&KEY_LOC, 1.0, Interp::Bezier);
        s.render_queue.add(crate::cinema::QueueJob {
            name: "Job1".into(),
            width: 320,
            height: 180,
            samples: 1,
            passes: 2,
            frame_start: 1,
            frame_end: 5,
            format: crate::cinema::JobFormat::Gif,
            status: crate::cinema::JobStatus::Running,
            transparent: false,
            note: String::new(),
        });

        let v1 = s.to_json().into_bytes();
        let v2 = s.to_bytes_v2().unwrap();
        assert!(crate::atlas_v2::is_v2_bytes(&v2));
        let mut cache = crate::atlas_v2::SaveCache::new();
        let v2_cached = s.to_bytes_v2_cached(&mut cache).unwrap();

        let from_v1 = Scene::from_bytes(&v1).unwrap();
        let from_v2 = Scene::from_bytes(&v2).unwrap();
        let from_v2_cached = Scene::from_bytes(&v2_cached).unwrap();
        assert_eq!(from_v2, from_v1);
        assert_eq!(from_v2_cached, from_v1);
        assert_eq!(from_v2.render_queue.jobs[0].status, crate::cinema::JobStatus::Waiting);
        // Verify O(1) id_index was rebuilt cleanly on v2 load.
        let cube_id = from_v2.objects[0].id;
        assert_eq!(from_v2.get(cube_id).unwrap().name, "Cube");
    }

    #[test]
    fn relink_textures_in_dir_matches_moved_and_renamed_file_by_hash() {
        let root = std::env::temp_dir().join(format!("atlas_test_relink_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let sub = root.join("moved_assets");
        std::fs::create_dir_all(&sub).unwrap();

        let payload = b"unique-png-texture-payload-for-b_t26-test";
        let moved_path = sub.join("renamed_albedo.png");
        std::fs::write(&moved_path, payload).unwrap();

        let mut s = Scene::startup();
        let mut slot = crate::texture::TextureSlot::from_path(
            root.join("missing/original_brick.png").to_string_lossy().into_owned(),
        );
        slot.compute_hash_from_bytes(payload);
        assert_ne!(slot.content_hash, 0);
        s.objects[0].material.base_tex = slot;

        let count = s.relink_textures_in_dir(&root);
        assert_eq!(count, 1);
        assert_eq!(
            std::path::Path::new(&s.objects[0].material.base_tex.path),
            moved_path.as_path()
        );
        // Running again when the file exists is a no-op.
        assert_eq!(s.relink_textures_in_dir(&root), 0);

        let _ = std::fs::remove_dir_all(&root);
    }
}
