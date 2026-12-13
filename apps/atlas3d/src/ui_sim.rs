//! Joints, force fields, soft bodies and fluids: the commands, the panels
//! that edit them and how they look in the viewport.

use crate::actions::Act;
use crate::app::App;
use crate::camera::Eye;
use crate::render::{Batch, ParticleDraw};
use crate::tr;
use atlas_core::fluid::{Fluid, Quality};
use atlas_core::forces::{FieldKind, ForceField};
use atlas_core::glam::{Mat4, Vec3};
use atlas_core::joints::{Joint, JointKind};
use atlas_core::mesh::MeshRef;
use atlas_core::particles::{ParticleTex, ParticleView};
use atlas_core::physics::BodyKind;
use atlas_core::scene::{ObjId, ObjKind, Object};
use atlas_core::sim;
use atlas_core::softbody::SoftBody;
use eframe::egui;

// ------------------------------------------------------------------ commands

impl App {
    /// A joint (an Empty) between the selected bodies: the first selected is
    /// body A, the active one body B. With one body selected it is pinned to
    /// the world.
    pub fn add_joint(&mut self, kind: JointKind) {
        self.set_object_mode();
        let bodies: Vec<ObjId> = self.selection.iter().copied().filter(|&id| self.scene.get(id).is_some_and(|o| o.mesh().is_some())).collect();
        let pos_of = |app: &App, id: ObjId| app.scene.world_matrix(id).w_axis.truncate();
        let mut joint = Joint::new(kind);
        let loc = match bodies.as_slice() {
            [] => self.scene.cursor,
            [b] => {
                joint.b = Some(*b);
                // A spring pinned to the world needs somewhere to hang from.
                pos_of(self, *b) + if kind == JointKind::Spring { Vec3::Z * 2.0 } else { Vec3::ZERO }
            }
            [.., a, b] => {
                joint.a = Some(*a);
                joint.b = Some(*b);
                (pos_of(self, *a) + pos_of(self, *b)) * 0.5
            }
        };
        // The simulation only moves Active bodies: make that work out of the box.
        let mut changed = false;
        for (id, kind) in [(joint.a, BodyKind::Passive), (joint.b, BodyKind::Active)] {
            if let Some(o) = id.and_then(|id| self.scene.get_mut(id)) {
                if o.physics == BodyKind::None {
                    o.physics = kind;
                    changed = true;
                }
            }
        }
        let mut o = Object::new(0, kind.name(), ObjKind::Empty);
        o.sim.joint = Some(joint);
        o.location = loc;
        let id = self.scene.add(o);
        self.select_only(id);
        self.label("Add Joint");
        self.toast(if bodies.is_empty() {
            tr("Joint added: pick Body A and Body B in its properties")
        } else if changed {
            tr("Joint added; the bodies became physics bodies")
        } else {
            tr("Joint added: move and turn it to set the pivot and axis")
        });
    }

    pub fn add_force_field(&mut self, kind: FieldKind) {
        let mut o = Object::new(0, format!("{} Field", kind.name()), ObjKind::Empty);
        o.sim.field = Some(ForceField::new(kind));
        self.add_object(o, "Add Force Field");
        self.toast(tr("Force field added: it pushes along its Z axis, rotate it to aim"));
    }

    pub fn clear_sim_cache(&mut self) {
        let n = self.scene.clear_sim_caches();
        if n > 0 {
            self.label("Clear Baked Simulation");
            self.toast(tr("Baked simulation cleared"));
        }
    }

    /// Turn the active fluid, as it looks this frame, into a normal mesh
    /// object (a smooth surface, or one droplet per particle).
    pub fn fluid_to_mesh(&mut self, droplets: bool) {
        let Some(id) = self.active() else { return };
        let Some(o) = self.scene.get(id) else { return };
        let Some(mesh) = sim::fluid_mesh(o, self.frame, droplets) else {
            self.toast(tr("Bake the fluid first"));
            return;
        };
        let mut mat = o.material.clone();
        mat.base_color[3] = 1.0;
        if mesh.faces.is_empty() {
            self.toast(tr("Nothing to convert"));
            return;
        }
        let name = if droplets { "Fluid Points" } else { "Fluid Mesh" };
        let mut n = Object::new(0, name, ObjKind::Mesh(MeshRef::new(mesh)));
        n.material = mat;
        let nid = self.scene.add(n);
        self.select_only(nid);
        self.label("Fluid to Mesh");
        self.toast(tr("Fluid converted at this frame"));
    }
}

// ----------------------------------------------------------------- viewport

const JOINT: [f32; 4] = [0.3, 0.9, 0.5, 1.0];
const FIELD: [f32; 4] = [0.4, 0.7, 1.0, 1.0];
const SEL: [f32; 4] = [1.0, 0.55, 0.1, 1.0];

fn circle(b: &mut Batch, w: &Mat4, axis: usize, r: f32, col: [f32; 4]) {
    let n = 24;
    let at = |i: usize| {
        let a = i as f32 / n as f32 * std::f32::consts::TAU;
        let (s, c) = a.sin_cos();
        let p = match axis {
            0 => Vec3::new(0.0, c, s),
            1 => Vec3::new(c, 0.0, s),
            _ => Vec3::new(c, s, 0.0),
        };
        w.transform_point3(p * r)
    };
    for i in 0..n {
        b.line(at(i), at(i + 1), col);
    }
}

fn arrow(b: &mut Batch, w: &Mat4, from: Vec3, to: Vec3, col: [f32; 4]) {
    b.line(w.transform_point3(from), w.transform_point3(to), col);
    let d = (to - from).normalize_or(Vec3::Z);
    let side = d.cross(Vec3::X).normalize_or(Vec3::Y) * 0.08;
    for s in [side, -side] {
        b.line(w.transform_point3(to), w.transform_point3(to - d * 0.15 + s), col);
    }
}

/// Lines that show what a joint or force field does (viewport only).
pub fn draw_helper(app: &App, o: &Object, w: &Mat4, selected: u8, extras: &mut Batch) {
    let sel = |c: [f32; 4]| if selected > 0 { SEL } else { c };
    if let Some(j) = &o.sim.joint {
        let col = sel(JOINT);
        let c = w.w_axis.truncate();
        for id in [j.a, j.b].into_iter().flatten() {
            if app.scene.get(id).is_some() {
                extras.line(c, app.scene.world_matrix(id).w_axis.truncate(), [col[0], col[1], col[2], 0.6]);
            }
        }
        match j.kind {
            JointKind::Hinge => {
                circle(extras, w, 2, 0.5, col);
                arrow(extras, w, Vec3::ZERO, Vec3::Z * 1.0, col);
            }
            JointKind::Slider => {
                arrow(extras, w, Vec3::NEG_Z * 1.0, Vec3::Z * 1.0, col);
            }
            JointKind::Fixed => {
                for a in Vec3::AXES {
                    extras.line(w.transform_point3(-a * 0.3), w.transform_point3(a * 0.3), col);
                }
            }
            JointKind::Spring => {
                for a in Vec3::AXES {
                    extras.line(w.transform_point3(-a * 0.2), w.transform_point3(a * 0.2), col);
                }
            }
        }
    }
    if let Some(f) = &o.sim.field {
        let col = sel(if f.enabled { FIELD } else { [0.5, 0.5, 0.5, 1.0] });
        let reach = if f.radius > 0.0 { f.radius } else { 1.0 };
        match f.kind {
            FieldKind::Wind => {
                for (x, y) in [(0.0, 0.0), (0.3, 0.0), (-0.3, 0.0), (0.0, 0.3), (0.0, -0.3)] {
                    arrow(extras, w, Vec3::new(x, y, 0.0), Vec3::new(x, y, 1.2), col);
                }
            }
            FieldKind::Vortex => {
                circle(extras, w, 2, 0.5, col);
                circle(extras, w, 2, 1.0, col);
                arrow(extras, w, Vec3::new(1.0, 0.0, 0.0), Vec3::new(1.0, 0.45, 0.0), col);
                arrow(extras, w, Vec3::new(-1.0, 0.0, 0.0), Vec3::new(-1.0, -0.45, 0.0), col);
            }
            FieldKind::Turbulence => {
                for a in 0..3 {
                    circle(extras, w, a, 0.6, col);
                }
            }
            FieldKind::Attractor => {
                for a in 0..3 {
                    circle(extras, w, a, 0.35, col);
                }
                let rev = f.strength < 0.0;
                for d in [Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Y] {
                    let (a, b) = if rev { (d * 0.4, d * 1.0) } else { (d * 1.0, d * 0.4) };
                    arrow(extras, w, a, b, col);
                }
            }
        }
        if f.radius > 0.0 && selected > 0 {
            // Reach, in world metres (ignores the empty's scale).
            let pos = Mat4::from_translation(w.w_axis.truncate());
            for a in 0..3 {
                circle(extras, &pos, a, reach, [col[0], col[1], col[2], 0.35]);
            }
        }
    }
}

/// Fluid particles as soft dots (also in renders).
pub fn draw_fluid(o: &Object, frame: f32, eye: &Eye, particles: &mut Vec<ParticleDraw>) {
    let Some(pts) = o.fluid_points(frame) else { return };
    let size = o.sim.cache.as_ref().map(|c| c.size).unwrap_or(0.1);
    let c = o.material.base_color;
    let (right, up, fwd) = (eye.right(), eye.up(), eye.forward());
    let mut data = Vec::with_capacity(pts.len() * 60);
    // Far first, so the dots overlap in order.
    let mut order: Vec<(f32, Vec3)> = pts.into_iter().map(|p| ((p - eye.pos).dot(fwd), p)).collect();
    order.sort_by(|a, b| b.0.total_cmp(&a.0));
    let tex = ParticleTex::Dot.shader_id();
    let h = size * 0.7;
    for (_, p) in order {
        let v = ParticleView { pos: p, vel: Vec3::ZERO, size: h * 2.0, rot: 0.0, color: [c[0], c[1], c[2], 0.9], tex: ParticleTex::Dot, additive: false, stretch: 0.0 };
        let corners = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
        let uvs = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)];
        let quad: Vec<Vec3> = corners.iter().map(|(a, b)| v.pos + right * (a * h) + up * (b * h)).collect();
        for i in [0, 1, 2, 0, 2, 3] {
            data.extend_from_slice(&[quad[i].x, quad[i].y, quad[i].z, v.color[0], v.color[1], v.color[2], v.color[3], uvs[i].0, uvs[i].1, tex]);
        }
    }
    particles.push(ParticleDraw { data, additive: false, keep: false });
}

// ------------------------------------------------------------------- panels

fn body_name(app: &App, id: Option<ObjId>) -> String {
    match id.and_then(|id| app.scene.get(id)) {
        Some(o) => o.name.clone(),
        None => tr("World (fixed)").to_string(),
    }
}

fn body_combo(app: &App, ui: &mut egui::Ui, salt: (ObjId, u8), label: &str, value: &mut Option<ObjId>) {
    ui.horizontal(|ui| {
        ui.label(label);
        egui::ComboBox::from_id_salt(salt).selected_text(body_name(app, *value)).show_ui(ui, |ui| {
            ui.selectable_value(value, None, tr("World (fixed)"));
            for o in app.scene.objects.iter().filter(|o| o.mesh().is_some()) {
                ui.selectable_value(value, Some(o.id), o.name.clone());
            }
        });
    });
}

/// Data tab of an Empty: turn it into a joint or a force field.
pub fn empty_props(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    use crate::ui::primitives::{hairline_sep, toggle_row};
    use crate::ui::scrub::elastic_scrub;
    use crate::ui::tokens;
    let t = tokens::of(ui);
    let Some(o) = app.scene.get(id).cloned() else { return };
    let mut s = o.sim.clone();
    hairline_sep(ui);
    ui.label(egui::RichText::new(tr("Joint")).font(tokens::font_semibold(tokens::type_scale::TITLE)).color(t.ink_primary));
    ui.label(egui::RichText::new(tr("Links two physics bodies. It turns or slides along its blue Z axis.")).color(t.ink_muted).small());
    ui.horizontal_wrapped(|ui| {
        if ui.selectable_label(s.joint.is_none(), tr("None")).clicked() {
            s.joint = None;
        }
        for k in JointKind::ALL {
            if ui.selectable_label(s.joint.as_ref().is_some_and(|j| j.kind == k), tr(k.name())).clicked()
                && s.joint.as_ref().map(|j| j.kind) != Some(k)
            {
                let mut j = Joint::new(k);
                if let Some(old) = &s.joint {
                    (j.a, j.b) = (old.a, old.b);
                }
                s.joint = Some(j);
                s.field = None;
            }
        }
    });
    if let Some(j) = s.joint.as_mut() {
        body_combo(app, ui, (id, 0), tr("Body A"), &mut j.a);
        body_combo(app, ui, (id, 1), tr("Body B"), &mut j.b);
        match j.kind {
            JointKind::Fixed => {}
            JointKind::Spring => {
                elastic_scrub(ui, ("j_stiff", id), tr("Stiffness"), &mut j.stiffness, 1.0, 1000.0, 1.0, "", false);
                elastic_scrub(ui, ("j_damp", id), tr("Damping"), &mut j.damping, 0.0, 100.0, 0.5, "", false);
                toggle_row(ui, tr("Limit the length"), &mut j.limits);
                if j.limits {
                    elastic_scrub(ui, ("j_smin", id), tr("Shortest"), &mut j.min, 0.0, 20.0, 0.1, " m", false);
                    elastic_scrub(ui, ("j_smax", id), tr("Longest"), &mut j.max, 0.0, 20.0, 0.1, " m", false);
                }
            }
            JointKind::Hinge => {
                toggle_row(ui, tr("Limit the angle"), &mut j.limits);
                if j.limits {
                    elastic_scrub(ui, ("j_hmin", id), tr("Minimum angle"), &mut j.min, -180.0, 0.0, 1.0, " deg", false);
                    elastic_scrub(ui, ("j_hmax", id), tr("Maximum angle"), &mut j.max, 0.0, 180.0, 1.0, " deg", false);
                }
            }
            JointKind::Slider => {
                toggle_row(ui, tr("Limit the travel"), &mut j.limits);
                if j.limits {
                    elastic_scrub(ui, ("j_lmin", id), tr("Back"), &mut j.min, -10.0, 0.0, 0.1, " m", false);
                    elastic_scrub(ui, ("j_lmax", id), tr("Forward"), &mut j.max, 0.0, 10.0, 0.1, " m", false);
                }
            }
        }
        ui.label(egui::RichText::new(tr("Bodies need Physics: Active (or Passive). Then use Bake.")).color(t.ink_muted).small());
    }
    hairline_sep(ui);
    ui.label(egui::RichText::new(tr("Force Field")).font(tokens::font_semibold(tokens::type_scale::TITLE)).color(t.ink_primary));
    ui.label(egui::RichText::new(tr("Pushes bodies, soft bodies, fluids and effects near it.")).color(t.ink_muted).small());
    ui.horizontal_wrapped(|ui| {
        if ui.selectable_label(s.field.is_none(), tr("None")).clicked() {
            s.field = None;
        }
        for k in FieldKind::ALL {
            if ui.selectable_label(s.field.as_ref().is_some_and(|f| f.kind == k), tr(k.name())).clicked()
                && s.field.as_ref().map(|f| f.kind) != Some(k)
            {
                s.field = Some(ForceField::new(k));
                s.joint = None;
            }
        }
    });
    if let Some(f) = s.field.as_mut() {
        toggle_row(ui, tr("Enabled"), &mut f.enabled);
        let (fmin, fmax) = if f.kind == FieldKind::Attractor { (-60.0, 60.0) } else { (-40.0, 40.0) };
        elastic_scrub(ui, ("f_str", id), tr("Strength"), &mut f.strength, fmin, fmax, 0.5, " m/s2", false);
        elastic_scrub(ui, ("f_rad", id), tr("Reach (0 = unlimited)"), &mut f.radius, 0.0, 30.0, 0.1, " m", false);
        if f.kind == FieldKind::Turbulence {
            elastic_scrub(ui, ("f_scl", id), tr("Gust size"), &mut f.scale, 0.2, 10.0, 0.1, " m", false);
        }
        let tip = match f.kind {
            FieldKind::Wind => tr("Blows along the blue Z axis."),
            FieldKind::Vortex => tr("Swirls around the blue Z axis."),
            FieldKind::Turbulence => tr("Random gusts that change over time."),
            FieldKind::Attractor => tr("Pulls toward it; a negative strength pushes away."),
        };
        ui.label(egui::RichText::new(tip).color(t.ink_muted).small());
    }
    if s != o.sim {
        if let Some(t_obj) = app.scene.get_mut(id) {
            t_obj.sim = s;
        }
        app.label("Simulation");
    }
}

/// Soft body and fluid sections for a mesh, inside Physics & Simulation disclosure.
pub fn mesh_props(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    use crate::ui::primitives::{hairline_sep, toggle_row};
    use crate::ui::scrub::elastic_scrub;
    use crate::ui::tokens::{self, space};
    let t = tokens::of(ui);
    let Some(o) = app.scene.get(id).cloned() else { return };
    if o.mesh().is_none() {
        return;
    }
    let mut s = o.sim.clone();
    let mut phys = o.physics;
    hairline_sep(ui);
    ui.label(egui::RichText::new(tr("Soft Body")).color(t.ink_primary));
    let mut soft = s.soft.is_some();
    toggle_row(ui, tr("Soft body (squashes and bounces)"), &mut soft)
        .on_hover_text(tr("Subdivide the mesh first for a smoother squish"));
    if soft && s.soft.is_none() {
        s.soft = Some(SoftBody::default());
        s.fluid = None;
        phys = BodyKind::None;
    } else if !soft {
        s.soft = None;
    }
    if let Some(sb) = s.soft.as_mut() {
        elastic_scrub(ui, ("sb_stiff", id), tr("Stiffness"), &mut sb.stiffness, 0.05, 1.0, 0.02, "", false);
        elastic_scrub(ui, ("sb_damp", id), tr("Damping"), &mut sb.damping, 0.0, 1.0, 0.02, "", false);
        ui.label(egui::RichText::new(tr("Low stiffness is jelly, high is almost rigid. Bounciness and friction come from Physics above.")).color(t.ink_muted).small());
        if o.mesh().is_some_and(|m| m.verts.len() > atlas_core::softbody::MAX_VERTS) {
            ui.colored_label(t.warn, tr("Too many vertices for a soft body"));
        }
    }
    ui.add_space(space::XS);
    ui.label(egui::RichText::new(tr("Fluid")).color(t.ink_primary));
    let mut fluid = s.fluid.is_some();
    toggle_row(ui, tr("Fluid source (fills this shape with liquid)"), &mut fluid)
        .on_hover_text(tr("A sphere-like mesh fills as a ball, anything else as a box"));
    if fluid && s.fluid.is_none() {
        s.fluid = Some(Fluid::default());
        s.soft = None;
        phys = BodyKind::None;
    } else if !fluid {
        s.fluid = None;
    }
    if let Some(f) = s.fluid.as_mut() {
        ui.label(egui::RichText::new(tr("Quality")).color(t.ink_secondary));
        ui.horizontal(|ui| {
            for q in Quality::ALL {
                let tip = match q {
                    Quality::Low => tr("Fewest particles: best for phones"),
                    Quality::Medium => tr("Balanced"),
                    Quality::High => tr("Most particles: slow to bake"),
                };
                if ui.selectable_label(f.quality == q, tr(q.name())).on_hover_text(tip).clicked() {
                    f.quality = q;
                }
            }
        });
        elastic_scrub(ui, ("fl_visc", id), tr("Thickness"), &mut f.viscosity, 0.0, 1.0, 0.02, "", false);
        elastic_scrub(ui, ("fl_dom", id), tr("Spread area"), &mut f.domain, 1.0, 6.0, 0.1, "", false);
        ui.label(egui::RichText::new(tr("The fluid spills over a floor this many times wider than the source. Rigid bodies marked Active or Passive block it.")).color(t.ink_muted).small());
    }
    if let Some(c) = &o.sim.cache {
        let what = if c.kind == atlas_core::sim::CacheKind::Points { tr("particles") } else { tr("vertices") };
        ui.label(egui::RichText::new(format!("{}: {} {} x {} {}", tr("Baked"), c.n, what, c.frames(), tr("frames"))).color(t.ink_muted).small());
        ui.horizontal_wrapped(|ui| {
            if c.kind == atlas_core::sim::CacheKind::Points {
                crate::panels::act_button(ui, app, Act::FluidToMesh, false);
                crate::panels::act_button(ui, app, Act::FluidToPoints, false);
            }
            crate::panels::act_button(ui, app, Act::ClearSimCache, false);
        });
    }
    if (o.sim.soft.is_some() && s.soft.is_none()) || (o.sim.fluid.is_some() && s.fluid.is_none()) {
        // The baked result belongs to the setting that was just switched off.
        s.cache = None;
    }
    if s != o.sim || phys != o.physics {
        if let Some(t_obj) = app.scene.get_mut(id) {
            t_obj.sim = s;
            t_obj.physics = phys;
        }
        app.label("Simulation");
    }
}

impl App {
    pub fn secondary_command(&mut self, act: Act) {
        use atlas_core::secondary::{Cloth, Spring, Capsule};
        match act {
            Act::EnableCloth => {if let Some(o)=self.active().and_then(|id|self.scene.get_mut(id)) {o.sim.cloth=Some(Cloth::default());}},
            Act::EnableSprings => {
                let root=self.active_bone.unwrap_or(0);
                if let Some(a)=self.active().and_then(|id|self.scene.get_mut(id)).and_then(|o|o.armature_mut()) {
                    if root<a.bones.len() {let mut chain=a.descendants(root);chain.push(root);for i in chain {a.bones[i].spring=Some(Spring::default());}}
                }
            },
            Act::AddSecondaryCollider => {
                let mut o=Object::new(0,"Cloth Collider",ObjKind::Empty);o.location=self.scene.cursor;o.sim.secondary_collider=Some(Capsule::default());
                let id=self.scene.add(o);self.select_only(id);
            },
            Act::BakeSecondary => match atlas_core::secondary::bake_copies(&mut self.scene) {
                Ok(ids)=>{if let Some(id)=ids.first(){self.select_only(*id);} },
                Err(e)=>{self.toast(e);return;}
            },
            _=>return,
        }
        self.label(act.label());
    }
}

pub fn secondary_props(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    use crate::ui::primitives::{hairline_sep, secondary_button};
    use crate::ui::scrub::elastic_scrub;
    use crate::ui::tokens;
    let t = tokens::of(ui);
    let Some(o) = app.scene.get(id).cloned() else { return };
    let mut sim = o.sim.clone();
    hairline_sep(ui);
    ui.label(egui::RichText::new(tr("Secondary Motion")).color(t.ink_primary));
    if o.mesh().is_some() {
        crate::panels::act_button(ui, app, Act::EnableCloth, false);
    }
    if sim.cloth.is_some() {
        if let Err(e) = atlas_core::secondary::cloth_vertices(&app.scene, id, app.frame) {
            ui.colored_label(t.warn, e);
        }
    }
    let mut disable_cloth = false;
    if let Some(c) = &mut sim.cloth {
        elastic_scrub(ui, ("cl_stiff", id), tr("Stiffness"), &mut c.stiffness, 0.0, 1.0, 0.02, "", false);
        elastic_scrub(ui, ("cl_damp", id), tr("Damping"), &mut c.damping, 0.0, 1.0, 0.02, "", false);
        elastic_scrub(ui, ("cl_grav", id), tr("Gravity"), &mut c.gravity, -2.0, 2.0, 0.05, "", false);
        ui.label(egui::RichText::new(tr("Pins follow the object; collisions never move pinned vertices")).color(t.ink_muted).small());
        let mut pins = c.pins.iter().map(usize::to_string).collect::<Vec<_>>().join(",");
        ui.label(egui::RichText::new(tr("Pinned vertex indices (comma separated)")).color(t.ink_secondary));
        if ui.text_edit_singleline(&mut pins).changed() {
            c.pins = pins.split(',').filter_map(|v| v.trim().parse().ok()).collect();
        }
        ui.horizontal_wrapped(|ui| {
            if secondary_button(ui, None, tr("Pin top edge"), egui::Vec2::ZERO).clicked() {
                if let Some(m) = o.mesh() {
                    let top = m.verts.iter().map(|p| p.z).fold(f32::NEG_INFINITY, f32::max);
                    c.pins = m.verts.iter().enumerate().filter(|(_, p)| (p.z - top).abs() < 0.001).map(|(i, _)| i).collect();
                }
            }
            if secondary_button(ui, None, tr("Pin left edge"), egui::Vec2::ZERO).clicked() {
                if let Some(m) = o.mesh() {
                    let left = m.verts.iter().map(|p| p.x).fold(f32::INFINITY, f32::min);
                    c.pins = m.verts.iter().enumerate().filter(|(_, p)| (p.x - left).abs() < 0.001).map(|(i, _)| i).collect();
                }
            }
            if secondary_button(ui, None, tr("Disable Cloth"), egui::Vec2::ZERO).clicked() {
                disable_cloth = true;
            }
        });
    }
    if disable_cloth {
        sim.cloth = None;
    }
    if let Some(c) = &mut sim.secondary_collider {
        elastic_scrub(ui, ("sc_rad", id), tr("Radius"), &mut c.radius, 0.01, 10.0, 0.05, " m", false);
        elastic_scrub(ui, ("sc_len", id), tr("Capsule length (zero is sphere)"), &mut c.b.z, 0.0, 10.0, 0.05, " m", false);
    }
    ui.horizontal_wrapped(|ui| {
        crate::panels::act_button(ui, app, Act::AddSecondaryCollider, false);
        crate::panels::act_button(ui, app, Act::BakeSecondary, false);
    });
    if sim != o.sim {
        if let Some(t_obj) = app.scene.get_mut(id) {
            t_obj.sim = sim;
        }
        app.label("Secondary Motion");
    }
}
