//! Draw Mode: drawing, filling and erasing strokes on a pencil object
//! (`atlas_core::pencil`), and turning the strokes into triangles for the
//! renderer. Strokes draw in final renders too.

use crate::app::{App, Mode};
use crate::camera::Eye;
use crate::render::ParticleDraw;
use crate::tr;
use atlas_core::glam::{Mat4, Vec2, Vec3};
use atlas_core::pencil::{self, Pencil, PencilPoint, Stroke};
use atlas_core::scene::{ObjId, ObjKind, Object};
use egui::{Color32, Pos2, Rect, Stroke as EStroke};

/// Sprite ids understood by the particle shader (`render.rs`).
const SOLID: f32 = 7.0;
const DISC: f32 = 8.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PenTool {
    /// Free-hand line.
    #[default]
    Draw,
    /// Free-hand outline that becomes a filled shape.
    Fill,
    /// Removes the parts of lines under the brush.
    Erase,
    /// Removes whole strokes it touches.
    EraseStroke,
}

impl PenTool {
    pub const ALL: [PenTool; 4] = [PenTool::Draw, PenTool::Fill, PenTool::Erase, PenTool::EraseStroke];
    pub fn label(self) -> &'static str {
        match self {
            PenTool::Draw => "Draw",
            PenTool::Fill => "Fill",
            PenTool::Erase => "Erase",
            PenTool::EraseStroke => "Erase Stroke",
        }
    }
}

/// Where new strokes are placed in 3D.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Placement {
    /// On a plane through the 3D cursor, facing the view.
    #[default]
    View,
    /// On the front plane (X–Z) through the 3D cursor: classic 2D animation.
    Front,
    /// On the surface of the models under the pen.
    Surface,
}

impl Placement {
    pub const ALL: [Placement; 3] = [Placement::View, Placement::Front, Placement::Surface];
    pub fn label(self) -> &'static str {
        match self {
            Placement::View => "View",
            Placement::Front => "Front",
            Placement::Surface => "Surface",
        }
    }
}

#[derive(Clone)]
pub struct PencilUi {
    pub tool: PenTool,
    pub placement: Placement,
    /// Display colours (as picked).
    pub color: [f32; 4],
    pub fill_color: [f32; 4],
    /// Line radius in screen pixels when drawn.
    pub radius_px: f32,
    pub eraser_px: f32,
    /// 0..1: how much the finished line is smoothed.
    pub smooth: f32,
    /// New keys start with a copy of the previous drawing.
    pub additive: bool,
    pub use_pressure: bool,
    pub pressure: f32,
    /// The line being drawn: object, local points, last screen point.
    pub live: Option<(ObjId, Vec<PencilPoint>, Pos2)>,
    pub erasing: bool,
    pub ring: Option<Pos2>,
}

impl Default for PencilUi {
    fn default() -> Self {
        Self {
            tool: PenTool::Draw,
            placement: Placement::View,
            color: [0.05, 0.05, 0.06, 1.0],
            fill_color: [0.95, 0.55, 0.25, 1.0],
            radius_px: 3.0,
            eraser_px: 18.0,
            smooth: 0.5,
            additive: false,
            use_pressure: true,
            pressure: 1.0,
            live: None,
            erasing: false,
            ring: None,
        }
    }
}

fn v2(p: Pos2) -> Vec2 {
    Vec2::new(p.x, p.y)
}

// ------------------------------------------------------------------ modes

impl App {
    pub fn active_pencil(&self) -> Option<ObjId> {
        self.active().filter(|id| self.scene.get(*id).is_some_and(|o| matches!(o.kind, ObjKind::Pencil(_))))
    }

    /// Adds an empty drawing object at the 3D cursor and starts drawing.
    pub fn add_pencil(&mut self) {
        self.set_object_mode();
        let mut o = Object::new(0, "Drawing", ObjKind::Pencil(Box::default()));
        o.location = self.scene.cursor;
        o.cast_shadow = false;
        let id = self.scene.add(o);
        self.select_only(id);
        self.label("Add Drawing");
        self.commit();
        self.mode = Mode::Draw;
    }

    /// A fresh 2D animation: a drawing object seen from the front through
    /// the camera, ready to draw frame by frame with onion skin.
    pub fn new_2d_animation(&mut self) {
        self.set_object_mode();
        let mut o = Object::new(0, "2D Animation", ObjKind::Pencil(Box::default()));
        if let ObjKind::Pencil(p) = &mut o.kind {
            p.layers[0].name = "Lines".into();
            p.add_layer("Colour");
            // Colour goes under the lines.
            p.layers.swap(0, 1);
            p.active_layer = 1;
            p.onion.enabled = true;
        }
        o.location = Vec3::ZERO;
        o.cast_shadow = false;
        let id = self.scene.add(o);
        self.select_only(id);
        self.scene.cursor = Vec3::ZERO;
        // Flat 2D colours: no film curve bending them (like Blender's
        // "Standard" view for 2D work).
        self.scene.look.tonemap = atlas_core::look::Tonemap::Standard;
        self.pencil.placement = Placement::Front;
        self.set_view(-90.0, 0.0);
        self.label("New 2D Animation");
        self.commit();
        self.mode = Mode::Draw;
        self.toast(tr("Draw on frame 1, move to another frame and draw the next drawing. The faint lines are the onion skin."));
    }

    pub fn toggle_draw(&mut self) {
        if self.mode == Mode::Draw {
            self.set_object_mode();
            return;
        }
        if self.active_pencil().is_none() {
            self.toast(tr("Select a drawing (Add > Drawing) to draw on it"));
            return;
        }
        self.set_object_mode();
        if let Some(id) = self.active() {
            self.selection = vec![id];
        }
        self.mode = Mode::Draw;
    }

    pub fn set_pen_tool(&mut self, t: PenTool) {
        if self.mode != Mode::Draw {
            self.toggle_draw();
        }
        self.pencil.tool = t;
    }

    fn with_pencil(&mut self, f: impl FnOnce(&mut Pencil)) {
        let Some(id) = self.active_pencil() else { return };
        if let Some(ObjKind::Pencil(p)) = self.scene.get_mut(id).map(|o| &mut o.kind) {
            f(p);
        }
    }

    pub fn pencil_add_layer(&mut self) {
        self.with_pencil(|p| {
            p.add_layer("Layer");
        });
        self.label("Add Drawing Layer");
    }

    /// Empties the drawing shown at this frame on the active layer.
    pub fn pencil_clear_frame(&mut self) {
        let frame = self.frame;
        self.with_pencil(|p| {
            if let Some(l) = p.active_layer_mut() {
                if let Some(i) = l.key_index_at(frame) {
                    l.frames[i].strokes.clear();
                }
            }
        });
        self.label("Clear Drawing");
    }

    /// Starts a new drawing at this frame (a key), blank or copied.
    pub fn pencil_insert_key(&mut self, copy: bool) {
        let frame = self.frame;
        self.with_pencil(|p| {
            if let Some(l) = p.active_layer_mut() {
                l.key_for_drawing(frame, copy);
            }
        });
        self.label("Insert Drawing Key");
    }

    pub fn pencil_delete_key(&mut self) {
        let f = self.frame.floor() as i32;
        self.with_pencil(|p| {
            if let Some(l) = p.active_layer_mut() {
                l.frames.retain(|k| k.frame != f);
            }
        });
        self.label("Delete Drawing Key");
    }

    /// Replaces the drawing object with a mesh of its current strokes.
    pub fn pencil_to_mesh(&mut self) {
        let Some(id) = self.active_pencil() else {
            self.toast(tr("Select a drawing first"));
            return;
        };
        let frame = self.frame;
        let Some(o) = self.scene.get(id).cloned() else { return };
        let ObjKind::Pencil(p) = &o.kind else { return };
        let strokes: Vec<&Stroke> = p.visible_strokes(frame).map(|(_, s)| s).collect();
        if strokes.is_empty() {
            self.toast(tr("Nothing drawn on this frame"));
            return;
        }
        let mesh = pencil::to_mesh(&strokes);
        let colour = strokes.iter().find(|s| s.fill.is_some()).and_then(|s| s.fill).unwrap_or(strokes[0].color);
        self.set_object_mode();
        let mut m = Object::new(0, format!("{} Mesh", o.name), ObjKind::Mesh(atlas_core::mesh::MeshRef::new(mesh)));
        m.location = o.location;
        m.rotation = o.rotation;
        m.scale = o.scale;
        m.parent = o.parent;
        m.material.base_color = [colour[0].powf(2.2), colour[1].powf(2.2), colour[2].powf(2.2), 1.0];
        let new = self.scene.add(m);
        self.select_only(new);
        self.label("Drawing to Mesh");
    }
}

// ------------------------------------------------------------------ input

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
    app.pencil.pressure = match p {
        Some(f) if f > 0.0 && app.pencil.use_pressure => f,
        _ if touching && app.pencil.use_pressure => app.pencil.pressure,
        _ => 1.0,
    };
}

/// World point for screen point `s` according to the placement.
fn place(app: &mut App, eye: &Eye, s: Vec2) -> Option<Vec3> {
    let (o, d) = eye.ray(s);
    let plane = |origin: Vec3, n: Vec3| -> Option<Vec3> {
        let den = d.dot(n);
        if den.abs() < 1e-6 {
            return None;
        }
        let t = (origin - o).dot(n) / den;
        (t > 0.0).then(|| o + d * t)
    };
    let cursor = app.scene.cursor;
    match app.pencil.placement {
        Placement::View => plane(cursor, eye.forward()),
        Placement::Front => plane(cursor, Vec3::Y).or_else(|| plane(cursor, eye.forward())),
        Placement::Surface => {
            let ids: Vec<ObjId> = app.scene.objects.iter().filter(|ob| ob.mesh().is_some() && app.scene.is_obj_visible(ob)).map(|ob| ob.id).collect();
            let mut best: Option<f32> = None;
            for id in ids {
                let w = app.scene.world_matrix(id);
                let Some((mesh, _)) = app.eval(id) else { continue };
                let inv = w.inverse();
                if let Some((t, _)) = mesh.raycast(inv.transform_point3(o), inv.transform_vector3(d)) {
                    let p = w.transform_point3(inv.transform_point3(o) + inv.transform_vector3(d) * t);
                    let tw = (p - o).length();
                    best = Some(best.map_or(tw, |b: f32| b.min(tw)));
                }
            }
            match best {
                // Slightly in front so the line is not hidden in the surface.
                Some(t) => Some(o + d * (t - eye.units_per_px(o + d * t) * 1.5)),
                None => plane(cursor, eye.forward()),
            }
        }
    }
}

pub fn viewport_input(app: &mut App, ctx: &egui::Context, rect: Rect, resp: &egui::Response, eye: &Eye, size: Vec2) {
    let (mods, pointer) = ctx.input(|i| (i.modifiers, i.pointer.latest_pos()));
    update_pressure(app, ctx);
    let busy = app.pencil.live.is_some() || app.pencil.erasing;
    crate::sculpt_tool::navigate(app, ctx, resp, size, busy);
    let Some(id) = app.active_pencil() else {
        app.set_object_mode();
        return;
    };
    let nav_zone = Rect::from_min_max(Pos2::new(rect.max.x - 150.0, rect.min.y), Pos2::new(rect.max.x, rect.min.y + 340.0));
    let erasing_tool = matches!(app.pencil.tool, PenTool::Erase | PenTool::EraseStroke) || mods.ctrl || mods.command;
    let pressed = !busy && resp.hovered() && !mods.alt && ctx.input(|i| i.pointer.primary_pressed());
    if pressed {
        if let Some(p) = ctx.input(|i| i.pointer.press_origin()).filter(|p| !nav_zone.contains(*p)) {
            if layer_locked(app, id) {
                app.toast(tr("This layer is locked"));
            } else if erasing_tool {
                app.pencil.erasing = true;
                erase_at(app, id, eye, p);
            } else {
                let inv = app.scene.world_matrix(id).inverse();
                if let Some(w) = place(app, eye, v2(p)) {
                    let pt = PencilPoint::new(inv.transform_point3(w), app.pencil.pressure);
                    app.pencil.live = Some((id, vec![pt], p));
                }
            }
            ctx.request_repaint();
        }
    }
    let down = ctx.input(|i| i.pointer.primary_down());
    if app.pencil.erasing {
        if down {
            if let Some(p) = pointer {
                erase_at(app, id, eye, p);
            }
            ctx.request_repaint();
        } else {
            app.pencil.erasing = false;
            app.label("Erase Drawing");
            app.commit();
        }
    }
    if let Some((sid, mut pts, last)) = app.pencil.live.take() {
        if down {
            if let Some(p) = pointer {
                if p.distance(last) >= 2.0 {
                    let inv = app.scene.world_matrix(sid).inverse();
                    if let Some(w) = place(app, eye, v2(p)) {
                        pts.push(PencilPoint::new(inv.transform_point3(w), app.pencil.pressure));
                    }
                    app.pencil.live = Some((sid, pts, p));
                } else {
                    app.pencil.live = Some((sid, pts, last));
                }
            } else {
                app.pencil.live = Some((sid, pts, last));
            }
            ctx.request_repaint();
        } else {
            finish_stroke(app, sid, pts, eye);
        }
    }
    if resp.secondary_clicked() {
        app.ui_state.ctx_menu_at = pointer;
    }
    app.pencil.ring = pointer.filter(|p| rect.contains(*p) && erasing_tool);
}

fn layer_locked(app: &App, id: ObjId) -> bool {
    match app.scene.get(id).map(|o| &o.kind) {
        Some(ObjKind::Pencil(p)) => p.layers.get(p.active_layer).is_none_or(|l| l.locked),
        _ => true,
    }
}

/// Smooths, thins out and stores the finished line on the active layer at
/// the current frame (a new key is made when the frame has none).
fn finish_stroke(app: &mut App, id: ObjId, mut pts: Vec<PencilPoint>, eye: &Eye) {
    let w = app.scene.world_matrix(id);
    let world_first = w.transform_point3(pts.first().map_or(Vec3::ZERO, |p| p.pos));
    let scale = w.transform_vector3(Vec3::X).length().max(1e-6);
    let unit = eye.units_per_px(world_first) / scale;
    let fill = app.pencil.tool == PenTool::Fill;
    if pts.len() == 1 {
        // A tap leaves a dot.
        let mut q = pts[0];
        q.pos += Vec3::X * unit * 0.5;
        pts.push(q);
    }
    if app.pencil.smooth > 0.0 {
        pencil::smooth(&mut pts, 0.5, (app.pencil.smooth * 6.0).round() as usize);
    }
    let pts = pencil::simplify(&pts, unit * 0.35);
    let mut s = Stroke::new(app.pencil.color, app.pencil.radius_px * unit);
    s.points = pts;
    if fill {
        s.cyclic = true;
        s.fill = Some(app.pencil.fill_color);
        if s.points.len() < 3 {
            return;
        }
    }
    let (frame, additive) = (app.frame, app.pencil.additive);
    if let Some(ObjKind::Pencil(p)) = app.scene.get_mut(id).map(|o| &mut o.kind) {
        if let Some(l) = p.active_layer_mut() {
            l.key_for_drawing(frame, additive).strokes.push(s);
        }
    }
    app.label(if fill { "Draw Fill" } else { "Draw Stroke" });
    app.commit();
}

fn erase_at(app: &mut App, id: ObjId, eye: &Eye, p: Pos2) {
    let w = app.scene.world_matrix(id);
    let r = app.pencil.eraser_px;
    let whole = app.pencil.tool == PenTool::EraseStroke;
    let frame = app.frame;
    let hit = |lp: Vec3| eye.project(w.transform_point3(lp)).is_some_and(|s| s.distance(v2(p)) <= r);
    if let Some(ObjKind::Pencil(pen)) = app.scene.get_mut(id).map(|o| &mut o.kind) {
        if let Some(l) = pen.active_layer_mut() {
            if let Some(i) = l.key_index_at(frame) {
                let strokes = &mut l.frames[i].strokes;
                if whole {
                    pencil::erase_strokes(strokes, hit);
                } else {
                    pencil::erase_points(strokes, hit);
                }
            }
        }
    }
}

/// The line being drawn and the eraser ring, on top of the view.
pub fn overlay(app: &App, painter: &egui::Painter, eye: &Eye) {
    if let Some((id, pts, _)) = &app.pencil.live {
        let w = app.scene.world_matrix(*id);
        let c = app.pencil.color;
        let col = Color32::from_rgba_unmultiplied((c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8, (c[3] * 255.0) as u8);
        let screen: Vec<Pos2> = pts.iter().filter_map(|p| eye.project(w.transform_point3(p.pos))).map(|s| Pos2::new(s.x, s.y)).collect();
        if app.pencil.tool == PenTool::Fill && screen.len() > 2 {
            let f = app.pencil.fill_color;
            let fc = Color32::from_rgba_unmultiplied((f[0] * 255.0) as u8, (f[1] * 255.0) as u8, (f[2] * 255.0) as u8, 90);
            painter.add(egui::Shape::closed_line(screen.clone(), EStroke::new(1.0, fc)));
        }
        for (i, seg) in screen.windows(2).enumerate() {
            let pr = pts.get(i + 1).map_or(1.0, |p| 0.15 + 0.85 * p.pressure);
            painter.line_segment([seg[0], seg[1]], EStroke::new((app.pencil.radius_px * 2.0 * pr).max(1.0), col));
        }
    }
    if let Some(p) = app.pencil.ring {
        painter.circle_stroke(p, app.pencil.eraser_px, EStroke::new(1.5, Color32::from_rgb(255, 120, 120)));
    }
}

// ------------------------------------------------------------------ drawing

/// Triangles for the strokes of a drawing object (and its onion skin when
/// it is being animated). `ghosts` adds the neighbouring drawings.
pub fn draw(p: &Pencil, w: &Mat4, eye: &Eye, frame: f32, ghosts: bool, out: &mut Vec<ParticleDraw>) {
    let mut data = Vec::new();
    if ghosts && p.onion.enabled {
        for l in p.layers.iter().filter(|l| l.visible) {
            let (prev, next) = l.neighbours(frame, p.onion.before as usize, p.onion.after as usize);
            for (keys, tint) in [(prev, p.onion.before_color), (next, p.onion.after_color)] {
                for (k, &i) in keys.iter().enumerate() {
                    let a = p.onion.opacity * l.opacity / (k as f32 + 1.0);
                    for s in &l.frames[i].strokes {
                        let c = [tint[0], tint[1], tint[2], a * s.color[3].max(0.5)];
                        push_stroke(&mut data, s, w, eye, c, None);
                    }
                }
            }
        }
    }
    for l in p.layers.iter().filter(|l| l.visible) {
        let Some(k) = l.drawing_at(frame) else { continue };
        for s in &k.strokes {
            let line = [s.color[0], s.color[1], s.color[2], s.color[3] * l.opacity];
            let fill = s.fill.map(|f| [f[0], f[1], f[2], f[3] * l.opacity]);
            push_stroke(&mut data, s, w, eye, line, fill);
        }
    }
    if !data.is_empty() {
        out.push(ParticleDraw { data, additive: false, keep: true });
    }
}

fn vert(data: &mut Vec<f32>, p: Vec3, c: [f32; 4], uv: (f32, f32), tex: f32) {
    data.extend_from_slice(&[p.x, p.y, p.z, c[0], c[1], c[2], c[3], uv.0, uv.1, tex]);
}

fn push_stroke(data: &mut Vec<f32>, s: &Stroke, w: &Mat4, eye: &Eye, line: [f32; 4], fill: Option<[f32; 4]>) {
    if s.points.is_empty() {
        return;
    }
    let pts: Vec<Vec3> = s.points.iter().map(|p| w.transform_point3(p.pos)).collect();
    let scale = w.transform_vector3(Vec3::X).length();
    if let Some(fc) = fill {
        for t in s.fill_triangles() {
            for i in t {
                vert(data, pts[i], fc, (0.5, 0.5), SOLID);
            }
        }
    }
    if line[3] <= 0.0 {
        return;
    }
    let n = pts.len();
    let rad: Vec<f32> = (0..n).map(|i| s.radius(i) * scale).collect();
    let fwd = eye.forward();
    let (right, up) = (eye.right(), eye.up());
    let segs = if s.cyclic && n > 2 { n } else { n - 1 };
    for i in 0..segs {
        let j = (i + 1) % n;
        let (a, b) = (pts[i], pts[j]);
        let side = (b - a).cross(fwd).normalize_or_zero();
        let (sa, sb) = (side * rad[i], side * rad[j]);
        let q = [a - sa, b - sb, b + sb, a + sa];
        for k in [0, 1, 2, 0, 2, 3] {
            vert(data, q[k], line, (0.5, 0.5), SOLID);
        }
    }
    // Round joins and ends. Semi-transparent lines skip inner joins so the
    // overlaps do not show as dark beads.
    let opaque = line[3] >= 0.99;
    for i in 0..n {
        let end = !s.cyclic && (i == 0 || i == n - 1);
        if !opaque && !end && n > 1 {
            continue;
        }
        let r = rad[i];
        let c = pts[i];
        let corners = [(-1.0f32, -1.0f32), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
        let q: Vec<Vec3> = corners.iter().map(|(x, y)| c + right * (x * r) + up * (y * r)).collect();
        for k in [0usize, 1, 2, 0, 2, 3] {
            let uv = ((corners[k].0 + 1.0) * 0.5, (corners[k].1 + 1.0) * 0.5);
            vert(data, q[k], line, uv, DISC);
        }
    }
}

/// Bounds of a drawing object's strokes in world space.
pub fn world_bounds(o: &Object, w: &Mat4) -> Option<(Vec3, Vec3)> {
    let ObjKind::Pencil(p) = &o.kind else { return None };
    let (a, b) = p.bounds()?;
    let mut lo = Vec3::splat(f32::MAX);
    let mut hi = Vec3::splat(f32::MIN);
    for i in 0..8 {
        let c = Vec3::new(if i & 1 == 0 { a.x } else { b.x }, if i & 2 == 0 { a.y } else { b.y }, if i & 4 == 0 { a.z } else { b.z });
        let q = w.transform_point3(c);
        lo = lo.min(q);
        hi = hi.max(q);
    }
    Some((lo, hi))
}

/// Is screen point `m` on one of the strokes shown at `frame`?
pub fn hit(o: &Object, w: &Mat4, eye: &Eye, frame: f32, m: Vec2, lim: f32) -> bool {
    let ObjKind::Pencil(p) = &o.kind else { return false };
    p.visible_strokes(frame).any(|(_, s)| {
        let pts: Vec<Vec2> = s.points.iter().filter_map(|q| eye.project(w.transform_point3(q.pos))).collect();
        pts.windows(2).any(|seg| dist_seg(m, seg[0], seg[1]) < lim) || pts.first().is_some_and(|q| q.distance(m) < lim)
    })
}

fn dist_seg(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let t = if ab.length_squared() > 1e-9 { ((p - a).dot(ab) / ab.length_squared()).clamp(0.0, 1.0) } else { 0.0 };
    p.distance(a + ab * t)
}

// ------------------------------------------------------------------ panels

fn tool_icon(t: PenTool) -> crate::ui::icons::Icon {
    use crate::ui::icons::Icon;
    match t {
        PenTool::Draw => Icon::Curve,
        PenTool::Fill => Icon::Droplet,
        PenTool::Erase => Icon::Close,
        PenTool::EraseStroke => Icon::Trash,
    }
}

/// Draw Mode tools along the bottom of the desktop view.
pub fn strip(app: &mut App, ui: &mut egui::Ui) {
    use crate::ui::primitives::{hairline_vsep, icon_button};
    let h = crate::ui::tokens::space::ROW_DESKTOP;
    for t in PenTool::ALL {
        if icon_button(ui, Some(tool_icon(t)), tr(t.label()), app.pencil.tool == t, egui::Vec2::new(0.0, h)).clicked() {
            app.pencil.tool = t;
        }
    }
    hairline_vsep(ui, 20.0);
    ui.label(tr("Line"));
    ui.color_edit_button_rgba_unmultiplied(&mut app.pencil.color);
    ui.label(tr("Fill"));
    ui.color_edit_button_rgba_unmultiplied(&mut app.pencil.fill_color);
    ui.add(egui::Slider::new(&mut app.pencil.radius_px, 0.5..=40.0).logarithmic(true).text(tr("Size")));
    hairline_vsep(ui, 20.0);
    egui::ComboBox::from_id_salt("pen_place").selected_text(tr(app.pencil.placement.label())).show_ui(ui, |ui| {
        for p in Placement::ALL {
            ui.selectable_value(&mut app.pencil.placement, p, tr(p.label()));
        }
    });
    onion_toggle(app, ui);
    layer_combo(app, ui);
}

fn onion_toggle(app: &mut App, ui: &mut egui::Ui) {
    let Some(id) = app.active_pencil() else { return };
    let mut on = matches!(app.scene.get(id).map(|o| &o.kind), Some(ObjKind::Pencil(p)) if p.onion.enabled);
    if ui.checkbox(&mut on, tr("Onion skin")).changed() {
        if let Some(ObjKind::Pencil(p)) = app.scene.get_mut(id).map(|o| &mut o.kind) {
            p.onion.enabled = on;
        }
        app.label("Onion skin");
    }
}

fn layer_combo(app: &mut App, ui: &mut egui::Ui) {
    let Some(id) = app.active_pencil() else { return };
    let Some(ObjKind::Pencil(p)) = app.scene.get(id).map(|o| &o.kind) else { return };
    let names: Vec<String> = p.layers.iter().map(|l| l.name.clone()).collect();
    let mut cur = p.active_layer.min(names.len().saturating_sub(1));
    let before = cur;
    egui::ComboBox::from_id_salt("pen_layer").selected_text(names.get(cur).cloned().unwrap_or_default()).show_ui(ui, |ui| {
        for (i, n) in names.iter().enumerate().rev() {
            ui.selectable_value(&mut cur, i, n);
        }
    });
    if cur != before {
        if let Some(ObjKind::Pencil(p)) = app.scene.get_mut(id).map(|o| &mut o.kind) {
            p.active_layer = cur;
        }
    }
}

/// Draw Mode buttons in the mobile bottom deck.
pub fn mobile_tools(app: &mut App, ui: &mut egui::Ui, sq: egui::Vec2, corner: u8, labels: bool) {
    use crate::ui::primitives::icon_button_r;
    for t in PenTool::ALL {
        let txt = if labels { tr(t.label()) } else { "" };
        if icon_button_r(ui, Some(tool_icon(t)), txt, app.pencil.tool == t, sq, corner).on_hover_text(tr(t.label())).clicked() {
            app.pencil.tool = t;
        }
    }
    let size = sq * 0.8;
    ui.scope(|ui| {
        ui.spacing_mut().interact_size = size;
        let c = if app.pencil.tool == PenTool::Fill { &mut app.pencil.fill_color } else { &mut app.pencil.color };
        ui.color_edit_button_rgba_unmultiplied(c);
    });
    onion_toggle(app, ui);
}

/// Properties of a drawing object (Data tab).
pub fn props(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    use crate::panels::act_button;
    use crate::actions::Act;
    let frame = app.frame;
    let Some(ObjKind::Pencil(p)) = app.scene.get(id).map(|o| o.kind.clone()) else { return };
    let mut p = *p;
    let before = p.clone();
    ui.label(egui::RichText::new(tr("Drawing")).strong());
    let keys = p.key_frames();
    ui.label(format!("{}: {}   {}: {}", tr("Strokes"), p.stroke_count(), tr("Keys"), keys.len()));
    if app.mode != Mode::Draw {
        act_button(ui, app, Act::ToggleDraw, false);
    }
    ui.add_space(4.0);
    ui.label(egui::RichText::new(tr("Layers")).strong());
    let mut remove = None;
    let mut up = None;
    let n = p.layers.len();
    for i in (0..n).rev() {
        let l = &mut p.layers[i];
        ui.horizontal(|ui| {
            use crate::ui::icons::Icon;
            use crate::ui::primitives::icon_button;
            let sq = egui::Vec2::splat(24.0);
            let active = p.active_layer == i;
            if ui.selectable_label(active, &l.name).clicked() {
                p.active_layer = i;
            }
            if icon_button(ui, Some(if l.visible { Icon::Eye } else { Icon::EyeOff }), "", false, sq).on_hover_text(tr("Visible")).clicked() {
                l.visible = !l.visible;
            }
            if icon_button(ui, Some(if l.locked { Icon::Lock } else { Icon::Unlock }), "", l.locked, sq).on_hover_text(tr("Lock")).clicked() {
                l.locked = !l.locked;
            }
            if i + 1 < n && icon_button(ui, Some(Icon::ChevronUp), "", false, sq).on_hover_text(tr("Move up")).clicked() {
                up = Some(i);
            }
            if n > 1 && icon_button(ui, Some(Icon::Trash), "", false, sq).on_hover_text(tr("Delete")).clicked() {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = up {
        p.layers.swap(i, i + 1);
        if p.active_layer == i {
            p.active_layer = i + 1;
        } else if p.active_layer == i + 1 {
            p.active_layer = i;
        }
    }
    if let Some(i) = remove {
        p.remove_layer(i);
    }
    let al = p.active_layer.min(p.layers.len() - 1);
    {
        let l = &mut p.layers[al];
        ui.horizontal(|ui| {
            ui.label(tr("Name"));
            ui.text_edit_singleline(&mut l.name);
        });
        ui.add(egui::Slider::new(&mut l.opacity, 0.0..=1.0).text(tr("Opacity")));
        let held = l.drawing_at(frame).map(|k| k.frame);
        ui.label(match held {
            Some(f) if f == frame.floor() as i32 => tr("This frame has its own drawing").to_string(),
            Some(f) => format!("{} {f}", tr("Showing the drawing from frame")),
            None => tr("No drawing yet: draw to start one here").to_string(),
        });
    }
    ui.add_space(4.0);
    ui.label(egui::RichText::new(tr("Onion skin")).strong());
    ui.checkbox(&mut p.onion.enabled, tr("Show neighbouring drawings"));
    if p.onion.enabled {
        ui.add(egui::Slider::new(&mut p.onion.before, 0..=5).text(tr("Before")));
        ui.add(egui::Slider::new(&mut p.onion.after, 0..=5).text(tr("After")));
        ui.add(egui::Slider::new(&mut p.onion.opacity, 0.05..=1.0).text(tr("Opacity")));
    }
    if p != before {
        if let Some(o) = app.scene.get_mut(id) {
            o.kind = ObjKind::Pencil(Box::new(p));
        }
        app.label("Drawing Layers");
    }
    ui.add_space(4.0);
    ui.label(egui::RichText::new(tr("Pencil")).strong());
    ui.horizontal(|ui| {
        ui.label(tr("Line"));
        ui.color_edit_button_rgba_unmultiplied(&mut app.pencil.color);
        ui.label(tr("Fill"));
        ui.color_edit_button_rgba_unmultiplied(&mut app.pencil.fill_color);
    });
    ui.add(egui::Slider::new(&mut app.pencil.radius_px, 0.5..=40.0).logarithmic(true).text(tr("Size")));
    ui.add(egui::Slider::new(&mut app.pencil.eraser_px, 4.0..=120.0).text(tr("Eraser size")));
    ui.add(egui::Slider::new(&mut app.pencil.smooth, 0.0..=1.0).text(tr("Smooth")));
    ui.checkbox(&mut app.pencil.use_pressure, tr("Pen pressure"));
    ui.checkbox(&mut app.pencil.additive, tr("New drawings start from the previous one"));
    ui.horizontal(|ui| {
        ui.label(tr("Place on"));
        for pl in Placement::ALL {
            ui.selectable_value(&mut app.pencil.placement, pl, tr(pl.label()));
        }
    });
    ui.add_space(4.0);
    for a in [Act::PencilAddLayer, Act::PencilInsertKey, Act::PencilCopyKey, Act::PencilDeleteKey, Act::PencilClearFrame, Act::PencilToMesh] {
        act_button(ui, app, a, false);
    }
    ui.label(egui::RichText::new(tr("Ctrl while drawing erases. Two fingers or the right mouse button move the view.")).small().weak());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawing_app() -> (App, ObjId, Eye) {
        let mut app = crate::app::test_app_empty();
        app.new_2d_animation();
        let id = app.active().unwrap();
        let eye = app.view.eye(Vec2::ZERO, Vec2::new(800.0, 600.0));
        (app, id, eye)
    }

    fn pen(app: &App, id: ObjId) -> &Pencil {
        match &app.scene.get(id).unwrap().kind {
            ObjKind::Pencil(p) => p,
            _ => panic!("not a drawing"),
        }
    }

    /// Screen points across the middle of the view.
    fn drag(app: &mut App, id: ObjId, eye: &Eye, from: Vec2, to: Vec2) {
        let inv = app.scene.world_matrix(id).inverse();
        let pts: Vec<PencilPoint> = (0..=20)
            .filter_map(|i| place(app, eye, from.lerp(to, i as f32 / 20.0)))
            .map(|w| PencilPoint::new(inv.transform_point3(w), 1.0))
            .collect();
        assert!(pts.len() > 10, "the pen lands on the drawing plane");
        finish_stroke(app, id, pts, eye);
    }

    #[test]
    fn a_2d_animation_starts_ready_to_draw() {
        let (app, id, _) = drawing_app();
        assert_eq!(app.mode, Mode::Draw);
        assert_eq!(app.pencil.placement, Placement::Front);
        let p = pen(&app, id);
        assert_eq!(p.layers.len(), 2);
        assert!(p.onion.enabled);
        assert_eq!(p.layers[p.active_layer].name, "Lines", "lines layer on top and active");
    }

    #[test]
    fn drawing_a_line_lands_on_the_front_plane_and_is_simplified() {
        let (mut app, id, eye) = drawing_app();
        drag(&mut app, id, &eye, Vec2::new(200.0, 300.0), Vec2::new(600.0, 300.0));
        let p = pen(&app, id);
        let s = &p.layers[p.active_layer].drawing_at(app.frame).unwrap().strokes[0];
        assert!(s.points.len() <= 4, "a straight drag keeps few points, got {}", s.points.len());
        assert!(s.points.iter().all(|q| q.pos.y.abs() < 1e-3), "front placement: y = 0");
        assert!(s.width > 0.0);
        // Clicking on the line picks the drawing.
        let w = app.scene.world_matrix(id);
        assert!(hit(app.scene.get(id).unwrap(), &w, &eye, app.frame, Vec2::new(400.0, 300.0), 8.0));
        assert!(!hit(app.scene.get(id).unwrap(), &w, &eye, app.frame, Vec2::new(400.0, 100.0), 8.0));
    }

    #[test]
    fn the_eraser_cuts_the_line_and_the_fill_tool_closes_shapes() {
        let (mut app, id, eye) = drawing_app();
        drag(&mut app, id, &eye, Vec2::new(200.0, 300.0), Vec2::new(600.0, 300.0));
        // Densify so there are points under the eraser.
        if let Some(ObjKind::Pencil(p)) = app.scene.get_mut(id).map(|o| &mut o.kind) {
            let l = p.active_layer_mut().unwrap();
            let s = &mut l.frames[0].strokes[0];
            let (a, b) = (s.points[0].pos, s.points.last().unwrap().pos);
            s.points = (0..=40).map(|i| PencilPoint::new(a.lerp(b, i as f32 / 40.0), 1.0)).collect();
        }
        app.pencil.tool = PenTool::Erase;
        erase_at(&mut app, id, &eye, Pos2::new(400.0, 300.0));
        let p = pen(&app, id);
        assert_eq!(p.layers[p.active_layer].frames[0].strokes.len(), 2, "cut in two");

        app.pencil.tool = PenTool::Fill;
        let inv = app.scene.world_matrix(id).inverse();
        let ring: Vec<PencilPoint> = (0..24)
            .filter_map(|i| {
                let a = i as f32 / 24.0 * std::f32::consts::TAU;
                place(&mut app, &eye, Vec2::new(400.0 + a.cos() * 100.0, 300.0 + a.sin() * 100.0))
            })
            .map(|w| PencilPoint::new(inv.transform_point3(w), 1.0))
            .collect();
        finish_stroke(&mut app, id, ring, &eye);
        let p = pen(&app, id);
        let s = p.layers[p.active_layer].frames[0].strokes.last().unwrap();
        assert!(s.cyclic && s.fill.is_some());
        assert!(!s.fill_triangles().is_empty());
    }

    #[test]
    fn keys_hold_drawings_over_time_and_convert_to_a_mesh() {
        let (mut app, id, eye) = drawing_app();
        app.set_frame(1.0);
        drag(&mut app, id, &eye, Vec2::new(200.0, 300.0), Vec2::new(600.0, 300.0));
        app.set_frame(8.0);
        assert_eq!(pen(&app, id).visible_strokes(8.0).count(), 1, "frame 1 still shows at 8");
        drag(&mut app, id, &eye, Vec2::new(200.0, 200.0), Vec2::new(600.0, 400.0));
        assert_eq!(pen(&app, id).key_frames(), vec![1, 8]);
        assert_eq!(pen(&app, id).visible_strokes(8.0).count(), 1, "frame 8 is a new drawing");
        app.pencil_delete_key();
        assert_eq!(pen(&app, id).key_frames(), vec![1]);
        app.pencil_to_mesh();
        let m = app.active_object().unwrap();
        assert!(m.mesh().is_some_and(|m| !m.faces.is_empty()));
    }

    #[test]
    fn locked_layers_refuse_drawing() {
        let (mut app, id, _) = drawing_app();
        if let Some(ObjKind::Pencil(p)) = app.scene.get_mut(id).map(|o| &mut o.kind) {
            let al = p.active_layer;
            p.layers[al].locked = true;
        }
        assert!(layer_locked(&app, id));
    }

    #[test]
    fn drawings_survive_saving() {
        let (mut app, id, eye) = drawing_app();
        drag(&mut app, id, &eye, Vec2::new(200.0, 300.0), Vec2::new(600.0, 300.0));
        let json = serde_json::to_string(&app.scene).unwrap();
        let back: atlas_core::scene::Scene = serde_json::from_str(&json).unwrap();
        assert_eq!(back.get(id).unwrap().kind, app.scene.get(id).unwrap().kind);
    }
}
