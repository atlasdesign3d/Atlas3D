//! Paint mode: texture paint (on the model and in the UV editor) and vertex
//! paint. Strokes run in screen pixels like Blender's unified brush size.
//! A texture being painted lives in a [`Canvas`]; when the stroke ends it is
//! written back to the material as an embedded PNG (one undo step per stroke).

use crate::actions::Act;
use crate::app::{App, Mode};
use crate::camera::Eye;
use crate::textures::TexImage;
use crate::tr;
use atlas_core::glam::{Mat4, Vec2, Vec3};
use atlas_core::mesh::Mesh;
use atlas_core::paint::{encode_srgb, Canvas, PaintBrush, PaintParams};
use atlas_core::scene::ObjId;
use atlas_core::texture::TextureSlot;
use eframe::egui::{self, Color32, Pos2, Rect, Stroke};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PaintTarget {
    Texture,
    Vertex,
}

/// Sizes offered for new textures.
pub const TEXTURE_SIZES: [u32; 4] = [256, 512, 1024, 2048];

/// Quick colors under the picker (easy to hit with a finger).
const SWATCHES: [[f32; 3]; 8] =
    [[0.0, 0.0, 0.0], [1.0, 1.0, 1.0], [0.9, 0.15, 0.15], [0.95, 0.55, 0.1], [0.95, 0.85, 0.15], [0.2, 0.7, 0.25], [0.2, 0.45, 0.9], [0.6, 0.3, 0.8]];

/// The canvas of the object being texture-painted.
struct Live {
    obj: ObjId,
    /// Key of the material slot this canvas mirrors (changes on undo).
    key: String,
    canvas: Canvas,
    /// Pixels changed since they were written to the material.
    unsaved: bool,
    rev: u64,
    image: Option<(u64, Arc<TexImage>)>,
}

pub struct PaintState {
    pub target: PaintTarget,
    pub brush: PaintBrush,
    /// Brush radius in screen pixels.
    pub size: f32,
    pub strength: f32,
    pub hardness: f32,
    /// RGBA 0..1 (display values).
    pub color: [f32; 4],
    pub mirror_x: bool,
    pub use_pressure: bool,
    pub new_size: u32,
    /// The next tap sets the clone source (touch has no Ctrl key).
    pub picking_source: bool,
    pub stroke: Option<PaintStroke>,
    pub ring: Option<(Pos2, f32)>,
    /// Latest pen/finger pressure (1 when the device reports none).
    pressure: f32,
    clone_uv: Option<Vec2>,
    clone_pos: Option<Vec3>,
    live: Option<Live>,
}

impl Default for PaintState {
    fn default() -> Self {
        Self {
            target: PaintTarget::Texture,
            brush: PaintBrush::Draw,
            size: 36.0,
            strength: 1.0,
            hardness: 0.5,
            color: [0.9, 0.15, 0.15, 1.0],
            mirror_x: false,
            use_pressure: true,
            new_size: 1024,
            picking_source: false,
            stroke: None,
            ring: None,
            pressure: 1.0,
            clone_uv: None,
            clone_pos: None,
            live: None,
        }
    }
}

/// An in-progress stroke (pointer still down).
#[derive(Clone, Debug)]
pub struct PaintStroke {
    id: ObjId,
    last: Vec2,
    /// Clone offset in texels / mesh-local units, fixed at the first dab.
    clone_tex: Option<(i32, i32)>,
    clone_vert: Option<Vec3>,
    /// Fill acts once per press.
    fill_done: bool,
}

impl PaintState {
    /// Pixels of the canvas being painted on `id`, when it mirrors `slot_key`.
    /// The image is marked `live` so the renderer refreshes one GPU texture.
    pub fn live_image(&mut self, id: ObjId, slot_key: &str) -> Option<Arc<TexImage>> {
        let l = self.live.as_mut()?;
        if l.obj != id || l.key != slot_key {
            return None;
        }
        if l.image.as_ref().is_none_or(|(r, _)| *r != l.rev) {
            l.image = Some((l.rev, Arc::new(image_of(&l.canvas, true))));
        }
        l.image.as_ref().map(|(_, i)| i.clone())
    }

    /// Revision of the live canvas (changes on every dab), for UI caches.
    pub fn live_rev(&self, id: ObjId, slot_key: &str) -> Option<u64> {
        self.live.as_ref().filter(|l| l.obj == id && l.key == slot_key).map(|l| l.rev)
    }

    fn effective(&self) -> (PaintParams, f32) {
        let p = if self.use_pressure { self.pressure.clamp(0.05, 1.0) } else { 1.0 };
        (
            PaintParams { brush: self.brush, color: self.color, strength: (self.strength * p).clamp(0.0, 1.0), hardness: self.hardness },
            self.size * (0.5 + 0.5 * p),
        )
    }
}

fn image_of(c: &Canvas, live: bool) -> TexImage {
    TexImage { width: c.width, height: c.height, rgba: c.rgba.clone(), live }
}

fn encode_png(c: &Canvas) -> Vec<u8> {
    use image::ImageEncoder;
    let mut png = Vec::new();
    let _ = image::codecs::png::PngEncoder::new(&mut png).write_image(&c.rgba, c.width, c.height, image::ExtendedColorType::Rgba8);
    png
}

fn v2(p: Pos2) -> Vec2 {
    Vec2::new(p.x, p.y)
}

fn base_dir(app: &App) -> Option<std::path::PathBuf> {
    app.file.as_ref().and_then(|p| p.parent().map(|p| p.to_path_buf()))
}

// ------------------------------------------------------------------ canvas

/// Drop a canvas that no longer matches the material (after undo/redo or a
/// texture change), and fix the target when the active object changes.
pub fn validate(app: &mut App) {
    if app.paint.stroke.is_some() {
        return;
    }
    let drop = match (&app.paint.live, app.active()) {
        (Some(l), Some(id)) => l.obj != id || app.scene.get(id).is_none_or(|o| o.material.base_tex.key() != l.key),
        (Some(_), None) => true,
        _ => false,
    };
    if drop {
        app.paint.live = None;
    }
}

/// Write the canvas back to the material as an embedded PNG.
pub fn flush(app: &mut App) {
    let dir = base_dir(app);
    let Some(l) = app.paint.live.as_mut() else { return };
    if !l.unsaved {
        return;
    }
    let png = encode_png(&l.canvas);
    let Some(o) = app.scene.get_mut(l.obj) else { return };
    let mut slot = TextureSlot::default();
    slot.embed_force(&png, "image/png");
    o.material.base_tex = slot.clone();
    l.key = slot.key();
    l.unsaved = false;
    app.tex_cache.insert(&slot, dir.as_deref(), Arc::new(image_of(&l.canvas, false)));
}

/// Leave paint mode cleanly (keeps the painted pixels).
pub fn leave(app: &mut App) {
    app.paint.stroke = None;
    app.paint.picking_source = false;
    app.paint.ring = None;
    flush(app);
    app.paint.live = None;
}

/// Cancel a stroke the user did not mean (a pinch started).
pub fn cancel_stroke(app: &mut App) {
    if app.paint.stroke.take().is_some() {
        flush(app);
    }
}

/// A new, flat texture for the object (its base color becomes the texture
/// color and the material color goes neutral, so the look is unchanged).
/// UVs are created when the mesh has none.
pub fn new_texture(app: &mut App, id: ObjId) {
    let size = app.paint.new_size;
    let Some(o) = app.scene.get_mut(id) else { return };
    let Some(mesh) = o.mesh_mut() else { return };
    let made_uvs = !mesh.has_uvs();
    if made_uvs {
        mesh.unwrap_smart(None);
    }
    let bc = o.material.base_color;
    let canvas = Canvas::new(size, size, [encode_srgb(bc[0]), encode_srgb(bc[1]), encode_srgb(bc[2]), 1.0]);
    o.material.base_color = [1.0, 1.0, 1.0, bc[3]];
    app.paint.live = Some(Live { obj: id, key: String::new(), canvas, unsaved: true, rev: 1, image: None });
    flush(app);
    app.label("New Paint Texture");
    let msg = if made_uvs {
        format!("{} {size}×{size} ({})", tr("Created a texture"), tr("UVs were created with Smart UV Unwrap"))
    } else {
        format!("{} {size}×{size}", tr("Created a texture"))
    };
    app.toast(msg);
}

/// Make sure texture painting can start on `id`: UVs and a canvas.
fn prepare_texture(app: &mut App, id: ObjId) -> bool {
    validate(app);
    if app.scene.get(id).and_then(|o| o.mesh()).is_none_or(|m| !m.has_uvs()) {
        if let Some(m) = app.scene.get_mut(id).and_then(|o| o.mesh_mut()) {
            m.unwrap_smart(None);
        }
        app.toast(tr("UVs were created with Smart UV Unwrap"));
    }
    if app.paint.live.as_ref().is_some_and(|l| l.obj == id) {
        return true;
    }
    let slot = app.scene.get(id).map(|o| o.material.base_tex.clone()).unwrap_or_default();
    if slot.empty() {
        new_texture(app, id);
        return app.paint.live.is_some();
    }
    let dir = base_dir(app);
    let Some(img) = app.tex_cache.get(&slot, dir.as_deref()) else {
        app.toast(tr("Could not read the texture"));
        return false;
    };
    match Canvas::from_rgba(img.width, img.height, img.rgba.clone()) {
        Some(canvas) => {
            app.paint.live = Some(Live { obj: id, key: slot.key(), canvas, unsaved: false, rev: 1, image: None });
            true
        }
        None => false,
    }
}

// ------------------------------------------------------------------ hits

struct Hit {
    local: Vec3,
    normal: Vec3,
    world: Vec3,
    face: usize,
    /// World scale of the object (brush radius is in world units).
    scale: f32,
}

fn hit_on(mesh: &Mesh, w: Mat4, eye: &Eye, m: Vec2) -> Option<Hit> {
    let inv = w.inverse();
    let (ro, rd) = eye.ray(m);
    let (lo, ld) = (inv.transform_point3(ro), inv.transform_vector3(rd));
    let (t, fi) = mesh.raycast(lo, ld)?;
    let local = lo + ld * t;
    let normal = mesh.face_normal(mesh.faces.get(fi)?).normalize_or(Vec3::Z);
    let s = w.to_scale_rotation_translation().0;
    Some(Hit { local, normal, world: w.transform_point3(local), face: fi, scale: ((s.x.abs() + s.y.abs() + s.z.abs()) / 3.0).max(1e-6) })
}

/// Raycast the active object. Texture paint hits the evaluated mesh (what is
/// on screen); vertex colors live on the base mesh.
fn raycast(app: &mut App, eye: &Eye, m: Vec2, id: ObjId) -> Option<Hit> {
    let w = app.scene.world_matrix(id);
    if app.paint.target == PaintTarget::Vertex {
        hit_on(app.scene.get(id)?.mesh()?, w, eye, m)
    } else {
        let (mesh, _) = app.eval(id)?;
        hit_on(&mesh, w, eye, m)
    }
}

fn mirrored(v: Vec3) -> Vec3 {
    Vec3::new(-v.x, v.y, v.z)
}

/// Apply one dab at `hit`. Returns true when something changed.
fn dab(app: &mut App, id: ObjId, hit: &Hit, st: &PaintStroke, eye: &Eye) -> bool {
    let (p, size) = app.paint.effective();
    let radius = size * eye.units_per_px(hit.world) / hit.scale;
    let mirror = app.paint.mirror_x;
    if app.paint.target == PaintTarget::Vertex {
        let Some(m) = app.scene.get_mut(id).and_then(|o| o.mesh_mut()) else { return false };
        return m.paint_vertices(hit.local, radius, &p, mirror, st.clone_vert);
    }
    let Some((mesh, _)) = app.eval(id) else { return false };
    let Some(l) = app.paint.live.as_mut() else { return false };
    let mut changed = l.canvas.dab_mesh(&mesh, hit.local, hit.normal, radius, &p, st.clone_tex);
    if mirror && p.brush != PaintBrush::Clone {
        changed |= l.canvas.dab_mesh(&mesh, mirrored(hit.local), mirrored(hit.normal), radius, &p, None);
    }
    if changed {
        l.unsaved = true;
        l.rev += 1;
    }
    changed
}

// ------------------------------------------------------------------ viewport

fn update_pressure(app: &mut App, ctx: &egui::Context) {
    let mut p = None;
    ctx.input(|i| {
        for e in &i.events {
            if let egui::Event::Touch { force: Some(f), .. } = e {
                p = Some(*f);
            }
        }
    });
    let touching = ctx.input(|i| i.any_touches());
    app.paint.pressure = match p {
        Some(f) if f > 0.0 => f,
        _ if touching => app.paint.pressure,
        _ => 1.0,
    };
}

fn begin_stroke(app: &mut App, eye: &Eye, p: Vec2, ctrl: bool) {
    let Some(id) = app.active() else { return };
    let Some(hit) = raycast(app, eye, p, id) else { return };
    let clone = app.paint.brush == PaintBrush::Clone;
    // Set the clone source (Ctrl+click, or the "set source" toggle on touch).
    if clone && (ctrl || app.paint.picking_source) {
        if app.paint.target == PaintTarget::Vertex {
            app.paint.clone_pos = Some(hit.local);
        } else if let Some((mesh, _)) = app.eval(id) {
            app.paint.clone_uv = mesh.uv_on_face(hit.face, hit.local);
        }
        app.paint.picking_source = false;
        app.toast(tr("Clone source set"));
        return;
    }
    let mut st = PaintStroke { id, last: p, clone_tex: None, clone_vert: None, fill_done: false };
    if app.paint.target == PaintTarget::Texture && !prepare_texture(app, id) {
        return;
    }
    if clone {
        if app.paint.target == PaintTarget::Vertex {
            st.clone_vert = app.paint.clone_pos.map(|s| hit.local - s);
        } else if let (Some(src), Some((mesh, _)), Some(l)) = (app.paint.clone_uv, app.eval(id), app.paint.live.as_ref()) {
            let here = mesh.uv_on_face(hit.face, hit.local).map(|uv| l.canvas.texel_of_uv(uv));
            let from = l.canvas.texel_of_uv(src);
            st.clone_tex = here.map(|h| (h.0 as i32 - from.0 as i32, h.1 as i32 - from.1 as i32));
        }
        if st.clone_tex.is_none() && st.clone_vert.is_none() {
            app.toast(tr("Ctrl+click to set the clone source first (or use Set clone source)"));
            return;
        }
    }
    app.label("Paint");
    dab(app, id, &hit, &st, eye);
    st.fill_done = app.paint.brush == PaintBrush::Fill;
    app.paint.stroke = Some(st);
}

/// Continue a stroke to screen point `m`: dabs every few pixels along the way.
fn advance(app: &mut App, eye: &Eye, st: &mut PaintStroke, m: Vec2) {
    let (_, px) = app.paint.effective();
    let spacing = (px * 0.2).max(2.0);
    let d = (m - st.last).length();
    if d < spacing || st.fill_done {
        return;
    }
    let n = ((d / spacing) as usize).min(48);
    let dir = (m - st.last) / d;
    for k in 1..=n {
        let q = st.last + dir * spacing * k as f32;
        if let Some(hit) = raycast(app, eye, q, st.id) {
            dab(app, st.id, &hit, st, eye);
        }
    }
    st.last = if n == 48 { m } else { st.last + dir * spacing * n as f32 };
}

/// Self-test helper: a whole stroke from `a` to `b` (screen points).
pub fn debug_stroke(app: &mut App, eye: &Eye, a: Vec2, b: Vec2) {
    begin_stroke(app, eye, a, false);
    if let Some(mut st) = app.paint.stroke.take() {
        advance(app, eye, &mut st, b);
    }
    flush(app);
}

/// Input for paint mode: navigation plus strokes (the primary button
/// paints, even in touch mode; orbit with Alt+drag, middle button or gizmo).
pub fn viewport_input(app: &mut App, ctx: &egui::Context, rect: Rect, resp: &egui::Response, eye: &Eye, size: Vec2) {
    let (mods, pointer) = ctx.input(|i| (i.modifiers, i.pointer.latest_pos()));
    update_pressure(app, ctx);
    crate::sculpt_tool::navigate(app, ctx, resp, size, app.paint.stroke.is_some());
    validate(app);
    // Strokes start on press (not after a drag threshold), but not on the
    // navigation gizmo (top-right).
    let nav_zone = Rect::from_min_max(Pos2::new(rect.max.x - 150.0, rect.min.y), Pos2::new(rect.max.x, rect.min.y + 340.0));
    if app.paint.stroke.is_none() && resp.hovered() && !mods.alt && ctx.input(|i| i.pointer.primary_pressed()) {
        if let Some(p) = ctx.input(|i| i.pointer.press_origin()) {
            if !nav_zone.contains(p) {
                begin_stroke(app, eye, v2(p), mods.ctrl || mods.command);
                ctx.request_repaint();
            }
        }
    }
    if let Some(mut st) = app.paint.stroke.clone() {
        if ctx.input(|i| i.pointer.primary_down()) {
            if let Some(p) = pointer {
                advance(app, eye, &mut st, v2(p));
                app.paint.stroke = Some(st);
            }
            ctx.request_repaint();
        } else {
            // Released: write the texture back (the undo step follows).
            app.paint.stroke = None;
            flush(app);
        }
    }
    if resp.secondary_clicked() {
        app.ui_state.ctx_menu_at = pointer;
    }
    let (_, px) = app.paint.effective();
    app.paint.ring = pointer.filter(|p| rect.contains(*p)).map(|p| (p, px));
}

/// Brush ring cursor, drawn on top of the 3D view.
pub fn overlay(app: &App, painter: &egui::Painter) {
    if let Some((p, r)) = app.paint.ring {
        draw_ring(painter, p, r, app.paint.hardness, app.paint.brush);
    }
}

fn draw_ring(painter: &egui::Painter, p: Pos2, r: f32, hardness: f32, brush: PaintBrush) {
    let col = match brush {
        PaintBrush::Erase => Color32::from_rgb(255, 120, 120),
        PaintBrush::Blur => Color32::from_rgb(130, 200, 255),
        PaintBrush::Clone => Color32::from_rgb(160, 255, 160),
        _ => Color32::from_rgb(255, 220, 90),
    };
    let r = r.clamp(3.0, 500.0);
    painter.circle_stroke(p, r, Stroke::new(1.5, col));
    painter.circle_stroke(p, r * hardness.clamp(0.0, 1.0), Stroke::new(1.0, col.gamma_multiply(0.45)));
    painter.circle_filled(p, 2.0, col);
}

// ------------------------------------------------------------------ UV editor

/// Painting directly on the image inside the UV editor. `to_uv` maps a
/// screen point to UV and `span` is the on-screen width of the 0..1 square.
pub fn uv_input(app: &mut App, ctx: &egui::Context, painter: &egui::Painter, id: ObjId, resp: &egui::Response, to_uv: impl Fn(Pos2) -> Vec2, span: f32) {
    if app.paint.target != PaintTarget::Texture {
        return;
    }
    update_pressure(app, ctx);
    let mods = ctx.input(|i| i.modifiers);
    let (_, px) = app.paint.effective();
    if let Some(p) = resp.hover_pos() {
        draw_ring(painter, p, px, app.paint.hardness, app.paint.brush);
    }
    let in_unit = |uv: Vec2| (0.0..=1.0).contains(&uv.x) && (0.0..=1.0).contains(&uv.y);
    if app.paint.stroke.is_none() && resp.hovered() && ctx.input(|i| i.pointer.primary_pressed()) {
        let Some(p) = ctx.input(|i| i.pointer.press_origin()) else { return };
        let uv = to_uv(p);
        if !in_unit(uv) {
            return;
        }
        let clone = app.paint.brush == PaintBrush::Clone;
        if clone && (mods.ctrl || mods.command || app.paint.picking_source) {
            app.paint.clone_uv = Some(uv);
            app.paint.picking_source = false;
            app.toast(tr("Clone source set"));
            return;
        }
        if !prepare_texture(app, id) {
            return;
        }
        let mut st = PaintStroke { id, last: v2(p), clone_tex: None, clone_vert: None, fill_done: app.paint.brush == PaintBrush::Fill };
        if clone {
            if let (Some(src), Some(l)) = (app.paint.clone_uv, app.paint.live.as_ref()) {
                let (a, b) = (l.canvas.texel_of_uv(uv), l.canvas.texel_of_uv(src));
                st.clone_tex = Some((a.0 as i32 - b.0 as i32, a.1 as i32 - b.1 as i32));
            } else {
                app.toast(tr("Ctrl+click to set the clone source first (or use Set clone source)"));
                return;
            }
        }
        app.label("Paint");
        uv_dab(app, uv, px / span, &st);
        app.paint.stroke = Some(st);
    }
    if let Some(mut st) = app.paint.stroke.clone().filter(|s| s.id == id) {
        if ctx.input(|i| i.pointer.primary_down()) {
            if let Some(p) = ctx.input(|i| i.pointer.latest_pos()) {
                let m = v2(p);
                let spacing = (px * 0.2).max(2.0);
                let d = (m - st.last).length();
                if d >= spacing && !st.fill_done {
                    let n = ((d / spacing) as usize).min(48);
                    let dir = (m - st.last) / d;
                    for k in 1..=n {
                        let q = st.last + dir * spacing * k as f32;
                        let uv = to_uv(Pos2::new(q.x, q.y));
                        if in_unit(uv) {
                            uv_dab(app, uv, px / span, &st);
                        }
                    }
                    st.last = if n == 48 { m } else { st.last + dir * spacing * n as f32 };
                    app.paint.stroke = Some(st);
                }
            }
            ctx.request_repaint();
        } else {
            app.paint.stroke = None;
            flush(app);
        }
    }
}

fn uv_dab(app: &mut App, uv: Vec2, radius_uv: f32, st: &PaintStroke) {
    let (p, _) = app.paint.effective();
    let Some(l) = app.paint.live.as_mut() else { return };
    if l.canvas.dab_uv(uv, radius_uv, &p, st.clone_tex) {
        l.unsaved = true;
        l.rev += 1;
    }
}

// ------------------------------------------------------------------ commands

/// Fill every vertex with the brush color.
pub fn fill_all_vertices(app: &mut App) {
    let c = app.paint.color;
    if let Some(id) = app.active() {
        if let Some(m) = app.scene.get_mut(id).and_then(|o| o.mesh_mut()) {
            m.fill_all_vertices(c);
            app.label("Fill Vertex Colors");
        }
    }
}

pub fn clear_vertex_colors(app: &mut App) {
    if let Some(id) = app.active() {
        if let Some(m) = app.scene.get_mut(id).and_then(|o| o.mesh_mut()) {
            m.clear_vcolors();
            app.label("Clear Vertex Colors");
        }
    }
}

/// PNG bytes of the active object's base texture (painted or not).
pub fn texture_png(app: &mut App) -> Option<Vec<u8>> {
    let id = app.active()?;
    flush(app);
    let slot = app.scene.get(id)?.material.base_tex.clone();
    let dir = base_dir(app);
    let img = app.tex_cache.get(&slot, dir.as_deref())?;
    Canvas::from_rgba(img.width, img.height, img.rgba.clone()).map(|c| encode_png(&c))
}

pub fn has_texture(app: &App) -> bool {
    app.active_object().is_some_and(|o| !o.material.base_tex.empty())
}

// ------------------------------------------------------------------ toolbar

fn brush_icon(b: PaintBrush) -> &'static str {
    match b {
        PaintBrush::Draw => "●",
        PaintBrush::Erase => "○",
        PaintBrush::Blur => "≈",
        PaintBrush::Clone => "❐",
        PaintBrush::Fill => "▣",
    }
}

/// Toolbar contents in paint mode (target, brushes, color, settings).
pub fn toolbar(app: &mut App, ui: &mut egui::Ui) {
    let labels = app.prefs.toolbar_labels;
    let big = egui::vec2(ui.available_width(), if app.prefs.touch { 40.0 } else { 30.0 });
    if labels {
        ui.label(egui::RichText::new(tr("Paint")).weak());
    }
    for (t, icon, name, tip) in [
        (PaintTarget::Texture, "🖼", "Texture", "Paint on the texture image"),
        (PaintTarget::Vertex, "▦", "Vertex Colors", "Paint colors on the vertices"),
    ] {
        let text = if labels { format!("{icon}  {}", tr(name)) } else { icon.to_string() };
        if ui.add_sized(big, egui::Button::selectable(app.paint.target == t, text)).on_hover_text(tr(tip)).clicked() && app.paint.target != t {
            flush(app);
            app.paint.target = t;
            app.paint.stroke = None;
            if t == PaintTarget::Texture {
                app.shading = crate::render::Shading::Material;
            }
        }
    }
    ui.separator();
    for b in PaintBrush::ALL {
        let text = if labels { format!("{}  {}", brush_icon(b), tr(b.name())) } else { brush_icon(b).to_string() };
        if ui.add_sized(big, egui::Button::selectable(app.paint.brush == b, text)).on_hover_text(tr(b.tip())).clicked() {
            app.paint.brush = b;
        }
    }
    if app.paint.brush == PaintBrush::Clone {
        let text = if labels { format!("⌖  {}", tr("Set clone source")) } else { "⌖".to_string() };
        if ui
            .add_sized(big, egui::Button::selectable(app.paint.picking_source, text))
            .on_hover_text(tr("Then tap the place to copy from (same as Ctrl+click)"))
            .clicked()
        {
            app.paint.picking_source = !app.paint.picking_source;
        }
    }
    ui.separator();
    ui.horizontal(|ui| {
        ui.color_edit_button_rgba_unmultiplied(&mut app.paint.color).on_hover_text(tr("Brush color"));
        ui.label(tr("Color"));
    });
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(3.0, 3.0);
        let side = if app.prefs.touch { 28.0 } else { 18.0 };
        for c in SWATCHES {
            let col = Color32::from_rgb((c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8);
            if ui.add_sized([side, side], egui::Button::new("").fill(col)).clicked() {
                app.paint.color = [c[0], c[1], c[2], app.paint.color[3]];
            }
        }
    });
    crate::ui::scrub::elastic_scrub(ui, "paint_size", tr("Size"), &mut app.paint.size, 3.0, 200.0, 1.0, " px", false);
    crate::ui::scrub::elastic_scrub(ui, "paint_strength", tr("Strength"), &mut app.paint.strength, 0.0, 1.0, 0.02, "", false);
    crate::ui::scrub::elastic_scrub(ui, "paint_hardness", tr("Hardness"), &mut app.paint.hardness, 0.0, 1.0, 0.02, "", false);
    crate::ui::primitives::toggle_row(ui, tr("Mirror X"), &mut app.paint.mirror_x).on_hover_text(tr("Mirror every stroke on the local X axis"));
    crate::ui::primitives::toggle_row(ui, tr("Pen pressure"), &mut app.paint.use_pressure).on_hover_text(tr("Use pen or finger pressure when the device reports it"));
    ui.separator();
    if app.paint.target == PaintTarget::Texture {
        let id = app.active();
        let info = id
            .and_then(|id| app.paint.live.as_ref().filter(|l| l.obj == id).map(|l| format!("{}×{}", l.canvas.width, l.canvas.height)))
            .or_else(|| app.active_object().filter(|o| !o.material.base_tex.empty()).map(|o| o.material.base_tex.display_name()));
        match info {
            Some(i) => ui.label(egui::RichText::new(format!("{}: {i}", tr("Texture"))).weak().small()),
            None => ui.label(egui::RichText::new(tr("No texture yet: your first stroke creates one.")).weak().small()),
        };
        egui::ComboBox::from_id_salt("paint_new_size").selected_text(format!("{0}×{0}", app.paint.new_size)).width(big.x).show_ui(ui, |ui| {
            for s in TEXTURE_SIZES {
                ui.selectable_value(&mut app.paint.new_size, s, format!("{s}×{s}"));
            }
        });
        for a in [Act::PaintNewTexture, Act::PaintExportPng, Act::UvEditor] {
            let en = a.enabled(app);
            let text = if labels { format!("{}  {}", a.icon(), tr(a.label())) } else { a.icon().to_string() };
            if ui.add_enabled(en, egui::Button::new(text).min_size(big)).on_hover_text(tr(a.label())).clicked() {
                a.run(app, ui.ctx());
            }
        }
    } else {
        for a in [Act::PaintFillAll, Act::PaintClearColors] {
            let en = a.enabled(app);
            let text = if labels { format!("{}  {}", a.icon(), tr(a.label())) } else { a.icon().to_string() };
            if ui.add_enabled(en, egui::Button::new(text).min_size(big)).on_hover_text(tr(a.label())).clicked() {
                a.run(app, ui.ctx());
            }
        }
        ui.add_space(6.0);
        ui.label(egui::RichText::new(tr("Vertex colors need a dense mesh: subdivide in Edit Mode first.")).weak().small());
    }
    ui.add_space(8.0);
    let t = if labels { "«" } else { "»" };
    if ui.small_button(t).on_hover_text(tr("Show or hide button names")).clicked() {
        app.prefs.toolbar_labels = !labels;
    }
}

/// Paint settings strip at the top of the UV editor.
pub fn uv_bar(app: &mut App, ui: &mut egui::Ui) {
    ui.horizontal_wrapped(|ui| {
        for b in PaintBrush::ALL {
            if ui.selectable_label(app.paint.brush == b, format!("{} {}", brush_icon(b), tr(b.name()))).on_hover_text(tr(b.tip())).clicked() {
                app.paint.brush = b;
            }
        }
        ui.color_edit_button_rgba_unmultiplied(&mut app.paint.color).on_hover_text(tr("Brush color"));
        crate::ui::scrub::elastic_scrub_w(ui, "uv_paint_size", tr("Size"), &mut app.paint.size, 3.0, 200.0, 1.0, " px", false, Some(130.0));
        crate::ui::scrub::elastic_scrub_w(ui, "uv_paint_strength", tr("Strength"), &mut app.paint.strength, 0.0, 1.0, 0.02, "", false, Some(130.0));
        crate::ui::scrub::elastic_scrub_w(ui, "uv_paint_hardness", tr("Hardness"), &mut app.paint.hardness, 0.0, 1.0, 0.02, "", false, Some(130.0));
        if app.paint.brush == PaintBrush::Clone {
            ui.toggle_value(&mut app.paint.picking_source, tr("Set clone source")).on_hover_text(tr("Then tap the place to copy from (same as Ctrl+click)"));
        }
    });
}

/// Is the app painting a texture right now (the UV editor paints instead of selecting)?
pub fn painting_texture(app: &App) -> bool {
    app.mode == Mode::Paint && app.paint.target == PaintTarget::Texture
}
