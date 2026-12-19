//! Dope Sheet: every key of every animated object, one row per channel.
//! Box select, move (G), scale (S), duplicate (Shift+D), delete (X) and
//! change interpolation of many keys at once. Also holds the timeline
//! markers strip (shared with the timeline) and the viewport motion paths.

use crate::actions::Act;
use crate::app::App;
use crate::graph_editor::{channel_label, curve_color, KeyRef};
use crate::tr;
use atlas_core::anim::{FCurve, Interp};
use atlas_core::scene::ObjId;
use atlas_core::timeline::{duplicate_keys, motion_path, transform_keys};
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke};
use std::collections::HashSet;

const ROW_H: f32 = 20.0;
const RULER_H: f32 = 16.0;
const MARK_H: f32 = 18.0;

#[derive(Clone, Copy, PartialEq)]
pub enum Op {
    Grab,
    Scale,
    Duplicate,
}

/// A running move / scale / duplicate. Curves are rebuilt from `start` on
/// every mouse move, so cancelling restores them exactly.
struct Modal {
    op: Op,
    origin: Option<f32>,
    pressed: bool,
    start: Vec<(ObjId, String, FCurve, Vec<usize>)>,
}

enum Drag {
    Box { start: Pos2 },
    Pan,
    Scrub,
}

#[derive(Default)]
pub struct DopeState {
    /// The bottom panel shows the dope sheet.
    pub open: bool,
    /// Show every animated object, not only the selected ones.
    pub all: bool,
    /// Draw motion paths of the selected objects in the viewport.
    pub paths: bool,
    /// Selected marker (index into `scene.markers`).
    pub marker: Option<usize>,
    /// Marker being renamed.
    pub rename: bool,
    view: Option<(f32, f32)>,
    scroll: f32,
    drag: Option<Drag>,
    modal: Option<Modal>,
    want: Option<Op>,
    collapsed: HashSet<ObjId>,
    /// (frame number, is dope sheet) when the pointer was over the timeline.
    hover: Option<(u64, bool)>,
    /// Marker being dragged: index and grab offset in frames.
    mdrag: Option<(usize, f32)>,
}

enum Row {
    Obj(ObjId),
    Chan(ObjId, String),
}

fn rows(app: &App) -> Vec<Row> {
    let ids: Vec<ObjId> = if app.dope.all { app.scene.objects.iter().map(|o| o.id).collect() } else { app.selection.clone() };
    let mut v = Vec::new();
    for id in ids {
        let Some(o) = app.scene.get(id) else { continue };
        if o.action.is_empty() {
            continue;
        }
        v.push(Row::Obj(id));
        if !app.dope.collapsed.contains(&id) {
            for (p, c) in &o.action.curves {
                if !c.keys.is_empty() {
                    v.push(Row::Chan(id, p.clone()));
                }
            }
        }
    }
    v
}

/// Every key of the object on `frame` (any channel).
fn keys_at(app: &App, obj: ObjId, frame: f32) -> Vec<KeyRef> {
    let mut out = Vec::new();
    if let Some(o) = app.scene.get(obj) {
        for (p, c) in &o.action.curves {
            for (idx, k) in c.keys.iter().enumerate() {
                if (k.frame - frame).abs() < 0.5 {
                    out.push(KeyRef { obj, path: p.clone(), idx });
                }
            }
        }
    }
    out
}

/// Keys the row shows: (frame, the keys it stands for).
fn row_keys(app: &App, row: &Row) -> Vec<(f32, Vec<KeyRef>)> {
    match row {
        Row::Chan(id, p) => app
            .scene
            .get(*id)
            .and_then(|o| o.action.curves.get(p))
            .map(|c| c.keys.iter().enumerate().map(|(idx, k)| (k.frame, vec![KeyRef { obj: *id, path: p.clone(), idx }])).collect())
            .unwrap_or_default(),
        Row::Obj(id) => {
            let frames = app.scene.get(*id).map(|o| o.action.key_frames()).unwrap_or_default();
            frames.into_iter().map(|f| (f, keys_at(app, *id, f))).collect()
        }
    }
}

// ------------------------------------------------------------------ commands

pub fn open(app: &mut App) {
    app.graph.open = false;
    app.dope.open = true;
}

pub fn select_all(app: &mut App) {
    open(app);
    let mut sel = HashSet::new();
    for r in rows(app) {
        if let Row::Chan(id, p) = r {
            let n = app.scene.get(id).and_then(|o| o.action.curves.get(&p)).map_or(0, |c| c.keys.len());
            sel.extend((0..n).map(|idx| KeyRef { obj: id, path: p.clone(), idx }));
        }
    }
    if sel.len() == app.graph.selected.len() {
        sel.clear();
    }
    app.graph.selected = sel;
}

pub fn frame_all(app: &mut App) {
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    for r in rows(app) {
        if let Row::Obj(id) = r {
            for f in app.scene.get(id).map(|o| o.action.key_frames()).unwrap_or_default() {
                lo = lo.min(f);
                hi = hi.max(f);
            }
        }
    }
    let (s, e) = (app.scene.frame_start as f32, app.scene.frame_end as f32);
    let (lo, hi) = if lo.is_finite() { (lo, hi.max(lo + 10.0)) } else { (s, e) };
    let m = (hi - lo) * 0.06;
    app.dope.view = Some((lo - m, hi + m));
    app.dope.scroll = 0.0;
}

/// Start moving / scaling / duplicating the selected keys.
pub fn begin(app: &mut App, op: Op) {
    open(app);
    app.dope.want = Some(op);
}

fn make_modal(app: &App, op: Op) -> Option<Modal> {
    let mut start: Vec<(ObjId, String, FCurve, Vec<usize>)> = Vec::new();
    for k in &app.graph.selected {
        let Some(c) = app.scene.get(k.obj).and_then(|o| o.action.curves.get(&k.path)) else { continue };
        match start.iter_mut().find(|(o, p, _, _)| *o == k.obj && *p == k.path) {
            Some(e) => e.3.push(k.idx),
            None => start.push((k.obj, k.path.clone(), c.clone(), vec![k.idx])),
        }
    }
    (!start.is_empty()).then_some(Modal { op, origin: None, pressed: false, start })
}

fn apply_modal(app: &mut App, m: &Modal, pivot: f32, scale: f32, offset: f32) {
    let mut ids = Vec::new();
    for (obj, path, base, sel) in &m.start {
        let mut c = base.clone();
        let picked = if m.op == Op::Duplicate { duplicate_keys(&mut c, sel) } else { sel.clone() };
        let new = transform_keys(&mut c, &picked, pivot, scale, offset);
        if let Some(cur) = app.scene.get_mut(*obj).and_then(|o| o.action.curves.get_mut(path)) {
            *cur = c;
        }
        app.graph.selected.retain(|k| !(k.obj == *obj && k.path == *path));
        app.graph.selected.extend(new.into_iter().map(|idx| KeyRef { obj: *obj, path: path.clone(), idx }));
        ids.push(*obj);
    }
    crate::graph_editor::refresh(app, ids.into_iter());
    app.label(match m.op {
        Op::Grab => "Move Keyframes",
        Op::Scale => "Scale Keyframes",
        Op::Duplicate => "Duplicate Keyframes",
    });
}

fn cancel_modal(app: &mut App, m: &Modal) {
    let mut ids = Vec::new();
    app.graph.selected.clear();
    for (obj, path, base, sel) in &m.start {
        if let Some(cur) = app.scene.get_mut(*obj).and_then(|o| o.action.curves.get_mut(path)) {
            *cur = base.clone();
        }
        app.graph.selected.extend(sel.iter().map(|&idx| KeyRef { obj: *obj, path: path.clone(), idx }));
        ids.push(*obj);
    }
    crate::graph_editor::refresh(app, ids.into_iter());
}

// ------------------------------------------------------------------ markers

pub fn add_marker(app: &mut App) {
    let f = app.frame.round() as i32;
    let i = app.scene.add_marker(f);
    app.dope.marker = Some(i);
    app.label("Add Marker");
}

pub fn delete_marker(app: &mut App) {
    if let Some(i) = app.dope.marker.take().filter(|i| *i < app.scene.markers.len()) {
        app.scene.markers.remove(i);
        app.label("Delete Marker");
    }
}

/// Marker under the playhead, else the selected one.
fn current_marker(app: &App) -> Option<usize> {
    let f = app.frame.round() as i32;
    app.scene.markers.iter().position(|m| m.frame == f).or(app.dope.marker.filter(|i| *i < app.scene.markers.len()))
}

/// Ctrl+B: the active object (a camera) or the scene camera takes over at the marker.
pub fn bind_camera(app: &mut App) {
    let cam = app
        .active()
        .filter(|id| app.scene.get(*id).is_some_and(|o| matches!(o.kind, atlas_core::scene::ObjKind::Camera(_))))
        .or(app.scene.active_camera);
    let Some(cam) = cam else {
        app.toast(tr("Select a camera first (or add one)"));
        return;
    };
    let i = match app.scene.markers.iter().position(|m| m.frame == app.frame.round() as i32) {
        Some(i) => i,
        None => app.scene.add_marker(app.frame.round() as i32),
    };
    app.scene.markers[i].camera = Some(cam);
    app.dope.marker = Some(i);
    let f = app.frame;
    app.scene.apply_animation(f);
    app.label("Bind Camera to Marker");
}

pub fn unbind_camera(app: &mut App) {
    if let Some(i) = current_marker(app) {
        app.scene.markers[i].camera = None;
        app.label("Unbind Camera from Marker");
    }
}

pub fn jump_marker(app: &mut App, next: bool) {
    if let Some(f) = app.scene.marker_jump(app.frame, next) {
        app.set_frame(f as f32);
        app.dope.marker = app.scene.markers.iter().position(|m| m.frame == f);
    }
}

pub fn toggle_preview_range(app: &mut App) {
    app.scene.preview_range = match app.scene.preview_range {
        Some(_) => None,
        None => {
            // Start from the keyed frames when there are any, else the scene range.
            let keys = app.key_frames();
            Some(match (keys.first(), keys.last()) {
                (Some(a), Some(b)) if b - a >= 2.0 => [*a as i32, *b as i32],
                _ => [app.scene.frame_start, app.scene.frame_end],
            })
        }
    };
    app.label("Preview Range");
}

/// "Markers" menu of the timeline and dope sheet headers (vector icon, zero emoji).
pub fn marker_menu(app: &mut App, ui: &mut egui::Ui) {
    let n = app.scene.markers.len();
    let title = if n == 0 {
        tr("Markers").to_string()
    } else {
        format!("{} ({n})", tr("Markers"))
    };
    let btn = crate::ui::primitives::dropdown_button(
        ui,
        Some(crate::ui::icons::Icon::Star),
        &title,
        n > 0,
        false,
        egui::Vec2::new(0.0, crate::ui::tokens::row_height(ui)),
    )
    .on_hover_text(tr("Markers: named flags on the timeline. A marker can switch the active camera (Ctrl+B). M adds one."));
    egui::Popup::menu(&btn).show(|ui| {
        ui.set_min_width(210.0);
        crate::ui::top_bar::menu_act_rows(
            ui,
            app,
            &[
                Act::AddMarker,
                Act::BindCameraToMarker,
                Act::UnbindCameraFromMarker,
                Act::RenameMarker,
                Act::DeleteMarker,
                Act::PrevMarker,
                Act::NextMarker,
            ],
        );
    });
}

fn rename_window(app: &mut App, ctx: &egui::Context) {
    if !app.dope.rename {
        return;
    }
    let Some(i) = app.dope.marker.filter(|i| *i < app.scene.markers.len()) else {
        app.dope.rename = false;
        return;
    };
    let mut open = true;
    let mut done = false;
    let before = app.scene.markers[i].name.clone();
    let win = egui::Window::new(tr("Rename Marker")).open(&mut open).collapsible(false).resizable(false);
    crate::ui::shell::mobile_constrain_compact_dialog(ctx, win).show(ctx, |ui| {
        let r = ui.add(egui::TextEdit::singleline(&mut app.scene.markers[i].name).desired_width(180.0));
        crate::ui::primitives::keep_focus(&r);
        ui.horizontal(|ui| {
            if ui.button(tr("OK")).clicked() || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
                done = true;
            }
        });
    });
    if app.scene.markers[i].name != before {
        app.label("Rename Marker");
    }
    if done || !open {
        app.dope.rename = false;
    }
}

/// Draws the markers in `strip` and handles clicking / dragging them.
/// Returns true when the pointer is busy with a marker (do not scrub).
pub fn marker_strip(app: &mut App, painter: &egui::Painter, resp: &egui::Response, strip: Rect, x_of: &dyn Fn(f32) -> f32, f_of: &dyn Fn(f32) -> f32) -> bool {
    if app.dope.marker.is_some_and(|i| i >= app.scene.markers.len()) {
        app.dope.marker = None;
    }
    painter.rect_filled(strip, 0.0, Color32::from_black_alpha(60));
    let sel = app.dope.marker;
    let cur = app.frame.round() as i32;
    for (i, m) in app.scene.markers.iter().enumerate() {
        let x = x_of(m.frame as f32);
        if x < strip.min.x - 4.0 || x > strip.max.x + 4.0 {
            continue;
        }
        let on = sel == Some(i);
        let col = if on { Color32::from_rgb(255, 235, 140) } else if m.frame == cur { Color32::WHITE } else { Color32::from_rgb(235, 170, 70) };
        let (y0, y1) = (strip.min.y + 3.0, strip.max.y - 3.0);
        painter.add(egui::Shape::convex_polygon(
            vec![egui::pos2(x, y0), egui::pos2(x + 5.0, y1), egui::pos2(x - 5.0, y1)],
            col,
            Stroke::new(1.0, Color32::BLACK),
        ));
        let name = if m.camera.is_some() { format!("🎥 {}", m.name) } else { m.name.clone() };
        painter.text(egui::pos2(x + 7.0, strip.center().y), egui::Align2::LEFT_CENTER, name, egui::FontId::proportional(10.0), col);
    }
    let touch = app.prefs.touch;
    let near = |app: &App, p: Pos2| -> Option<usize> {
        let r = if touch { 18.0 } else { 9.0 };
        app.scene.markers.iter().enumerate().map(|(i, m)| (i, (x_of(m.frame as f32) - p.x).abs())).filter(|(_, d)| *d < r).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(i, _)| i)
    };
    if resp.drag_started() {
        if let Some(p) = resp.ctx.input(|i| i.pointer.press_origin()).filter(|p| strip.contains(*p)) {
            if let Some(i) = near(app, p) {
                app.dope.marker = Some(i);
                app.dope.mdrag = Some((i, f_of(p.x) - app.scene.markers[i].frame as f32));
            }
        }
    }
    if let Some((i, off)) = app.dope.mdrag {
        if resp.dragged() {
            if let (Some(p), true) = (resp.ctx.pointer_latest_pos(), i < app.scene.markers.len()) {
                app.scene.markers[i].frame = (f_of(p.x) - off).round() as i32;
                app.label("Move Marker");
            }
        } else {
            app.dope.mdrag = None;
        }
        return true;
    }
    if resp.clicked() || resp.double_clicked() {
        if let Some(p) = resp.interact_pointer_pos().filter(|p| strip.contains(*p)) {
            if let Some(i) = near(app, p) {
                app.dope.marker = Some(i);
                let f = app.scene.markers[i].frame as f32;
                app.set_frame(f);
                if resp.double_clicked() {
                    app.dope.rename = true;
                }
                return true;
            }
        }
    }
    false
}

/// Called every frame the timeline or dope sheet is visible.
fn mark_hover(app: &mut App, ctx: &egui::Context, hovered: bool, dope: bool) {
    if hovered {
        app.dope.hover = Some((ctx.cumulative_frame_nr(), dope));
    }
}

pub fn mark_timeline_hover(app: &mut App, ctx: &egui::Context, hovered: bool) {
    mark_hover(app, ctx, hovered, false);
    rename_window(app, ctx);
}

/// Keys that act while the pointer is over the timeline / dope sheet. Runs
/// before the global shortcuts; returns true when it used the key.
pub fn keys(app: &mut App, ctx: &egui::Context) -> bool {
    let Some((n, dope)) = app.dope.hover else { return false };
    if n + 1 < ctx.cumulative_frame_nr() || app.dope.modal.is_some() {
        return false;
    }
    let none = egui::Modifiers::NONE;
    let key = |ctx: &egui::Context, m: egui::Modifiers, k: egui::Key| ctx.input_mut(|i| i.consume_key(m, k));
    if key(ctx, none, egui::Key::M) {
        add_marker(app);
        return true;
    }
    if !dope {
        return false;
    }
    if key(ctx, none, egui::Key::G) {
        begin(app, Op::Grab);
    } else if key(ctx, none, egui::Key::S) {
        begin(app, Op::Scale);
    } else if key(ctx, egui::Modifiers::SHIFT, egui::Key::D) {
        begin(app, Op::Duplicate);
    } else if key(ctx, none, egui::Key::X) || key(ctx, none, egui::Key::Delete) {
        if app.graph.selected.is_empty() {
            return false;
        }
        crate::graph_editor::delete_selected(app);
    } else if key(ctx, egui::Modifiers::ALT, egui::Key::A) {
        app.graph.selected.clear();
    } else if key(ctx, none, egui::Key::A) {
        select_all(app);
    } else if key(ctx, none, egui::Key::Home) {
        frame_all(app);
    } else {
        return false;
    }
    true
}

// ------------------------------------------------------------------ UI

pub fn show(app: &mut App, ui: &mut egui::Ui, compact: bool) {
    let ctx = ui.ctx().clone();
    rename_window(app, &ctx);
    // Drop selections that no longer exist (undo, deleted objects…).
    let valid: HashSet<KeyRef> = app
        .graph
        .selected
        .iter()
        .filter(|k| app.scene.get(k.obj).and_then(|o| o.action.curves.get(&k.path)).is_some_and(|c| k.idx < c.keys.len()))
        .cloned()
        .collect();
    app.graph.selected = valid;
    if app.dope.view.is_none() {
        frame_all(app);
    }
    toolbar(app, ui);
    let rows = rows(app);
    let avail = ui.available_rect_before_wrap().intersect(ui.clip_rect());
    if avail.width() < 120.0 || avail.height() < 50.0 {
        return;
    }
    if rows.is_empty() {
        ui.centered_and_justified(|ui| {
            ui.weak(if app.dope.all { tr("Nothing is animated yet (insert keyframes with I)") } else { tr("Select an animated object to see its keys (or tick “All objects”)") });
        });
        // Markers stay usable without keys.
    }
    let list_w = if compact { 96.0 } else { 150.0 };
    let rect = avail;
    let grid = Rect::from_min_max(egui::pos2(rect.min.x + list_w, rect.min.y), rect.max);
    let strip = Rect::from_min_max(egui::pos2(grid.min.x, grid.max.y - MARK_H), grid.max);
    let body = Rect::from_min_max(egui::pos2(rect.min.x, rect.min.y + RULER_H), egui::pos2(rect.max.x, strip.min.y));
    ui.allocate_rect(rect, Sense::hover());
    let resp = ui.interact(rect, ui.scope_id().with("dope_area"), Sense::click_and_drag());
    mark_hover(app, &ctx, resp.hovered() || resp.dragged(), true);
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, ui.visuals().extreme_bg_color);
    let (x0, x1) = app.dope.view.unwrap_or((0.0, 100.0));
    let x_of = |f: f32| grid.min.x + (f - x0) / (x1 - x0) * grid.width();
    let f_of = |x: f32| x0 + (x - grid.min.x) / grid.width() * (x1 - x0);

    // Vertical scroll limits.
    let content_h = rows.len() as f32 * ROW_H;
    let max_scroll = (content_h - body.height()).max(0.0);
    app.dope.scroll = app.dope.scroll.clamp(0.0, max_scroll);
    let sy = app.dope.scroll;
    let row_y = move |i: usize| body.min.y + i as f32 * ROW_H - sy;

    // Shading outside the scene range, band of the preview range, ruler.
    let shade = Color32::from_black_alpha(50);
    let (s, e) = (app.scene.frame_start as f32, app.scene.frame_end as f32);
    let (xs, xe) = (x_of(s).clamp(grid.min.x, grid.max.x), x_of(e).clamp(grid.min.x, grid.max.x));
    painter.rect_filled(Rect::from_min_max(grid.min, egui::pos2(xs, grid.max.y)), 0.0, shade);
    painter.rect_filled(Rect::from_min_max(egui::pos2(xe, grid.min.y), grid.max), 0.0, shade);
    if let Some([a, b]) = app.scene.preview_range {
        let (xa, xb) = (x_of(a.min(b) as f32).clamp(grid.min.x, grid.max.x), x_of(a.max(b) as f32).clamp(grid.min.x, grid.max.x));
        painter.rect_filled(Rect::from_min_max(egui::pos2(xa, grid.min.y), egui::pos2(xb, grid.min.y + RULER_H)), 0.0, Color32::from_rgba_unmultiplied(230, 140, 50, 90));
    }
    let step = nice_frames(x1 - x0, grid.width());
    let mut f = (x0 / step).floor() * step;
    while f <= x1 {
        let x = x_of(f);
        painter.line_segment([egui::pos2(x, grid.min.y + RULER_H), egui::pos2(x, grid.max.y)], Stroke::new(1.0, Color32::from_white_alpha(12)));
        painter.text(egui::pos2(x, grid.min.y + 1.0), egui::Align2::CENTER_TOP, format!("{}", f as i32), egui::FontId::proportional(10.0), Color32::GRAY);
        f += step;
    }

    // Rows.
    let body_painter = painter.with_clip_rect(body);
    let touch = app.prefs.touch;
    let hit_r = if touch { 14.0 } else { 8.0 };
    let key_r = if touch { 6.5 } else { 5.0 };
    let probe = ui.input(|i| i.pointer.press_origin()).filter(|_| resp.drag_started()).or(ctx.pointer_latest_pos());
    let mut hit: Option<(f32, Vec<KeyRef>)> = None;
    for (i, row) in rows.iter().enumerate() {
        let y = row_y(i);
        if y + ROW_H < body.min.y || y > body.max.y {
            continue;
        }
        let cy = y + ROW_H * 0.5;
        let band = Rect::from_min_max(egui::pos2(rect.min.x, y), egui::pos2(rect.max.x, y + ROW_H));
        let is_obj = matches!(row, Row::Obj(_));
        if is_obj {
            body_painter.rect_filled(band, 0.0, Color32::from_white_alpha(10));
        } else if i % 2 == 1 {
            body_painter.rect_filled(band, 0.0, Color32::from_white_alpha(4));
        }
        // Name column.
        let name_rect = Rect::from_min_max(band.min, egui::pos2(grid.min.x, band.max.y));
        let name_painter = painter.with_clip_rect(name_rect.intersect(body));
        match row {
            Row::Obj(id) => {
                let n = app.scene.get(*id).map(|o| o.name.clone()).unwrap_or_default();
                let arrow = if app.dope.collapsed.contains(id) { "▸" } else { "▾" };
                name_painter.text(egui::pos2(name_rect.min.x + 4.0, cy), egui::Align2::LEFT_CENTER, format!("{arrow} {n}"), egui::FontId::proportional(11.0), Color32::WHITE);
            }
            Row::Chan(_, p) => {
                name_painter.rect_filled(Rect::from_center_size(egui::pos2(name_rect.min.x + 16.0, cy), egui::vec2(8.0, 8.0)), 2.0, curve_color(p));
                name_painter.text(egui::pos2(name_rect.min.x + 24.0, cy), egui::Align2::LEFT_CENTER, channel_label(p), egui::FontId::proportional(10.5), Color32::from_gray(200));
            }
        }
        let keys = row_keys(app, row);
        // Hold bars between equal values.
        if let Row::Chan(id, p) = row {
            if let Some(c) = app.scene.get(*id).and_then(|o| o.action.curves.get(p)) {
                for w in c.keys.windows(2) {
                    if (w[0].value - w[1].value).abs() < 1e-5 {
                        let r = Rect::from_min_max(egui::pos2(x_of(w[0].frame).max(grid.min.x), cy - 2.0), egui::pos2(x_of(w[1].frame).min(grid.max.x), cy + 2.0));
                        if r.width() > 0.0 {
                            body_painter.rect_filled(r, 1.0, Color32::from_rgb(120, 120, 130).gamma_multiply(0.6));
                        }
                    }
                }
            }
        }
        for (frame, refs) in keys {
            let p = egui::pos2(x_of(frame), cy);
            if p.x < grid.min.x - 8.0 || p.x > grid.max.x + 8.0 {
                continue;
            }
            let selected = !refs.is_empty() && refs.iter().all(|k| app.graph.selected.contains(k));
            let (fill, edge) = match (selected, is_obj) {
                (true, _) => (Color32::from_rgb(255, 160, 40), Color32::WHITE),
                (false, true) => (Color32::from_gray(210), Color32::BLACK),
                (false, false) => (Color32::from_rgb(200, 170, 60), Color32::BLACK),
            };
            let r = key_r;
            body_painter.add(egui::Shape::convex_polygon(vec![p + egui::vec2(0.0, -r), p + egui::vec2(r, 0.0), p + egui::vec2(0.0, r), p + egui::vec2(-r, 0.0)], fill, Stroke::new(1.0, edge)));
            if let Some(m) = probe.filter(|m| m.x >= grid.min.x && body.contains(*m) && (m.y - cy).abs() < ROW_H * 0.5) {
                let d = m.distance(p);
                if d < hit_r && hit.as_ref().is_none_or(|(b, _)| d < *b) {
                    hit = Some((d, refs));
                }
            }
        }
    }
    let hit: Option<Vec<KeyRef>> = hit.map(|h| h.1);

    // Playhead (Cool Slate-Lavender accent).
    let t = crate::ui::tokens::of(ui);
    let px = x_of(app.frame);
    if (grid.min.x..=grid.max.x).contains(&px) {
        painter.line_segment([egui::pos2(px, grid.min.y), egui::pos2(px, grid.max.y)], Stroke::new(2.0, t.accent));
        painter.rect_filled(Rect::from_center_size(egui::pos2(px, grid.min.y + 7.0), egui::vec2(30.0, 14.0)), 3.0, t.accent);
        let ink = if t.dark { t.bg_deep } else { Color32::WHITE };
        painter.text(egui::pos2(px, grid.min.y + 7.0), egui::Align2::CENTER_CENTER, (app.frame as i32).to_string(), egui::FontId::monospace(11.0), ink);
    }
    painter.line_segment([egui::pos2(grid.min.x, rect.min.y), egui::pos2(grid.min.x, rect.max.y)], Stroke::new(1.0, Color32::from_white_alpha(40)));

    // Markers.
    let busy = marker_strip(app, &painter, &resp, strip, &x_of, &f_of);

    // ---------------------------------------------------------- modal
    if let Some(op) = app.dope.want.take() {
        if let Some(m) = make_modal(app, op) {
            app.dope.modal = Some(m);
        } else {
            app.toast(tr("Select some keys first"));
        }
    }
    if let Some(mut m) = app.dope.modal.take() {
        let (esc, rclick, down, released) = ui.input(|i| (i.key_pressed(egui::Key::Escape), i.pointer.secondary_pressed(), i.pointer.primary_down(), i.pointer.primary_released()));
        if esc || rclick {
            cancel_modal(app, &m);
        } else {
            if let Some(p) = ctx.pointer_latest_pos() {
                let origin = *m.origin.get_or_insert(p.x);
                if down {
                    m.pressed = true;
                }
                let pivot = app.frame.round();
                let (offset, scale) = match m.op {
                    Op::Scale => {
                        let (a, b) = (f_of(origin) - pivot, f_of(p.x) - pivot);
                        (0.0, if a.abs() > 0.5 { b / a } else { 1.0 })
                    }
                    _ => ((f_of(p.x) - f_of(origin)).round(), 1.0),
                };
                apply_modal(app, &m, pivot, scale, offset);
            }
            if released && m.pressed {
                // Confirmed: the change is already in the scene.
            } else {
                app.dope.modal = Some(m);
            }
        }
        ctx.request_repaint();
        return;
    }

    // ---------------------------------------------------------- input
    let (mods, scroll, zoom, multi, middle) = ui.input(|i| (i.modifiers, i.smooth_scroll_delta(), i.zoom_delta(), i.multi_touch(), i.pointer.middle_down()));
    if resp.hovered() || resp.dragged() {
        let at = ctx.pointer_latest_pos().map(|p| f_of(p.x));
        if let Some(mt) = multi {
            app.dope.drag = None;
            let d = mt.translation_delta.x / grid.width() * (x1 - x0);
            app.dope.scroll = (app.dope.scroll - mt.translation_delta.y).clamp(0.0, max_scroll);
            pan_zoom(app, -d, 1.0 / mt.zoom_delta_2d.x.max(0.01), Some(f_of(mt.center_pos.x)));
        } else {
            if zoom != 1.0 {
                pan_zoom(app, 0.0, 1.0 / zoom, at);
            }
            if scroll.y != 0.0 {
                if max_scroll > 0.0 && !mods.command {
                    app.dope.scroll = (app.dope.scroll - scroll.y).clamp(0.0, max_scroll);
                } else {
                    pan_zoom(app, 0.0, (-scroll.y * 0.004).exp(), at);
                }
            }
            if scroll.x != 0.0 {
                pan_zoom(app, -scroll.x / grid.width() * (x1 - x0), 1.0, None);
            }
        }
    }
    if resp.drag_started() && multi.is_none() && !busy {
        let origin = probe.unwrap_or(grid.center());
        app.dope.drag = Some(if middle || resp.dragged_by(egui::PointerButton::Secondary) {
            Drag::Pan
        } else if origin.y < body.min.y && origin.x >= grid.min.x {
            Drag::Scrub
        } else if origin.x < grid.min.x || origin.y >= strip.min.y {
            Drag::Pan
        } else if let Some(refs) = hit.clone() {
            if !refs.iter().all(|k| app.graph.selected.contains(k)) {
                if !mods.shift {
                    app.graph.selected.clear();
                }
                app.graph.selected.extend(refs);
            }
            app.dope.want = Some(Op::Grab);
            // The drag itself is the move: it ends when the button is released.
            if let Some(m) = make_modal(app, Op::Grab) {
                app.dope.modal = Some(Modal { origin: Some(origin.x), pressed: true, ..m });
            }
            app.dope.want = None;
            return;
        } else if touch {
            Drag::Pan
        } else {
            Drag::Box { start: origin }
        });
    }
    if let (Some(drag), Some(m)) = (app.dope.drag.take(), ctx.pointer_latest_pos()) {
        let keep = resp.dragged();
        match &drag {
            Drag::Pan => {
                let d = ui.input(|i| i.pointer.delta());
                pan_zoom(app, -d.x / grid.width() * (x1 - x0), 1.0, None);
                app.dope.scroll = (app.dope.scroll - d.y).clamp(0.0, max_scroll);
            }
            Drag::Scrub => app.set_frame(f_of(m.x).round()),
            Drag::Box { start } => {
                let r = Rect::from_two_pos(*start, m);
                painter.rect(r, 0.0, t.accent_subtle, Stroke::new(1.0, t.accent), egui::StrokeKind::Inside);
                if !keep {
                    if !mods.shift {
                        app.graph.selected.clear();
                    }
                    let mut inside = Vec::new();
                    for (i, row) in rows.iter().enumerate() {
                        let cy = row_y(i) + ROW_H * 0.5;
                        if cy < r.min.y - ROW_H * 0.5 || cy > r.max.y + ROW_H * 0.5 || cy < body.min.y || cy > body.max.y {
                            continue;
                        }
                        for (frame, refs) in row_keys(app, row) {
                            if (r.min.x..=r.max.x).contains(&x_of(frame)) && cy >= r.min.y - ROW_H * 0.5 && cy <= r.max.y + ROW_H * 0.5 {
                                inside.extend(refs);
                            }
                        }
                    }
                    app.graph.selected.extend(inside);
                }
            }
        }
        if keep {
            app.dope.drag = Some(drag);
        }
    }
    if resp.clicked() && !busy {
        if let Some(at) = resp.interact_pointer_pos() {
            if (at.y < body.min.y || at.y >= strip.min.y) && at.x >= grid.min.x {
                app.set_frame(f_of(at.x).round());
            } else if at.x < grid.min.x && at.y >= body.min.y {
                let i = ((at.y - body.min.y + app.dope.scroll) / ROW_H) as usize;
                match rows.get(i) {
                    Some(Row::Obj(id)) if at.x < rect.min.x + 18.0 => {
                        if !app.dope.collapsed.remove(id) {
                            app.dope.collapsed.insert(*id);
                        }
                    }
                    Some(row) => {
                        if !mods.shift {
                            app.graph.selected.clear();
                        }
                        app.graph.selected.extend(row_keys(app, row).into_iter().flat_map(|k| k.1));
                    }
                    None => {}
                }
            } else {
                match hit.clone() {
                    Some(refs) => {
                        if mods.shift {
                            if refs.iter().all(|k| app.graph.selected.contains(k)) {
                                for k in &refs {
                                    app.graph.selected.remove(k);
                                }
                            } else {
                                app.graph.selected.extend(refs);
                            }
                        } else {
                            app.graph.selected.clear();
                            app.graph.selected.extend(refs);
                        }
                    }
                    None if !mods.shift => {
                        app.graph.selected.clear();
                        app.dope.marker = None;
                    }
                    None => {}
                }
            }
        }
    }
    if resp.double_clicked() && hit.is_none() && !busy {
        frame_all(app);
    }
    let tip = if touch {
        tr("Tap a key to select it · drag a key to move the selection · one finger pans, pinch zooms")
    } else {
        tr("Click a key to select (Shift adds) · drag keys to move them · drag empty space to box select · G move · S scale · Shift+D duplicate · X delete · A select all · wheel zooms · middle or right drag pans")
    };
    resp.on_hover_text(tip);
}

fn nice_frames(range: f32, px: f32) -> f32 {
    let raw = (range * 50.0 / px.max(1.0)).max(1.0);
    [1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0, 500.0, 1000.0, 5000.0].into_iter().find(|s| *s >= raw).unwrap_or(10000.0)
}

/// Pan by `dx` frames and zoom by `factor` (> 1 zooms out) around `at`.
fn pan_zoom(app: &mut App, dx: f32, factor: f32, at: Option<f32>) {
    let Some((a, b)) = app.dope.view else { return };
    let c = at.unwrap_or((a + b) * 0.5);
    let f = factor.clamp(0.2, 5.0);
    let (na, nb) = (c + (a - c) * f + dx, c + (b - c) * f + dx);
    if nb - na > 4.0 && nb - na < 1e6 {
        app.dope.view = Some((na, nb));
    }
}

fn toolbar(app: &mut App, ui: &mut egui::Ui) {
    ui.horizontal_wrapped(|ui| {
        let tool = |ui: &mut egui::Ui, app: &mut App, a: Act, tip: &str| {
            let r = ui.add_enabled(a.enabled(app), egui::Button::new(format!("{} {}", a.icon(), tr(a.label())))).on_hover_text(tr(tip));
            if r.clicked() {
                a.run(app, ui.ctx());
            }
        };
        ui.checkbox(&mut app.dope.all, tr("All objects")).on_hover_text(tr("Show every animated object, not only the selected ones"));
        tool(ui, app, Act::DopeFrameAll, "Fit every key in view (Home)");
        ui.separator();
        tool(ui, app, Act::DopeGrab, "Move the selected keys in time: move the mouse, click to confirm, Esc to cancel (G)");
        tool(ui, app, Act::DopeScale, "Stretch the selected keys around the current frame (S)");
        tool(ui, app, Act::DopeDuplicate, "Copy the selected keys and move the copies (Shift+D)");
        tool(ui, app, Act::GraphDeleteKeys, "Delete the selected keys (X)");
        ui.separator();
        let has = !app.graph.selected.is_empty();
        let current: Option<Interp> = {
            let mut it = app.graph.selected.iter().filter_map(|k| app.scene.get(k.obj)?.action.curves.get(&k.path)?.keys.get(k.idx).map(|k| k.interp));
            let first = it.next();
            first.filter(|f| it.all(|i| i == *f))
        };
        let text = match current {
            Some(i) => tr(i.name()).to_string(),
            None if has => "—".to_string(),
            None => tr("Interpolation").to_string(),
        };
        ui.add_enabled_ui(has, |ui| {
            egui::ComboBox::from_id_salt("dope_interp")
                .selected_text(text)
                .show_ui(ui, |ui| {
                    for i in Interp::ALL {
                        if ui.selectable_label(current == Some(i), tr(i.name())).clicked() {
                            crate::graph_editor::set_interp(app, i);
                        }
                    }
                })
                .response
                .on_hover_text(tr("How the selected keys blend into the next one"));
        });
        marker_menu(app, ui);
        if has {
            ui.weak(format!("{} {}", app.graph.selected.len(), tr("selected")));
        }
        if app.dope.modal.is_some() {
            ui.colored_label(Color32::from_rgb(255, 190, 90), tr("Move the mouse · click to confirm · Esc to cancel"));
        }
    });
}

// ------------------------------------------------------------------ motion paths

/// Motion paths of the selected objects, drawn over the viewport: warm
/// before the current frame, cool after, big dots on keyframes.
pub fn draw_paths(app: &App, painter: &egui::Painter, eye: &crate::camera::Eye) {
    if !app.dope.paths {
        return;
    }
    let (s, e) = app.scene.playback_range();
    let span = (e - s).max(1);
    let step = (span / 240).max(1);
    let cur = app.frame;
    let to = |p: atlas_core::glam::Vec3| eye.project(p).map(|v| Pos2::new(v.x, v.y));
    for &id in app.selection.iter().take(8) {
        if !atlas_core::onion::moves(&app.scene, id) {
            continue;
        }
        let pts = motion_path(&app.scene, id, s, e, step);
        let keys = app.scene.get(id).map(|o| o.action.key_frames()).unwrap_or_default();
        let screen: Vec<(f32, Option<Pos2>)> = pts.iter().map(|(f, p)| (*f, to(*p))).collect();
        for w in screen.windows(2) {
            if let (Some(a), Some(b)) = (w[0].1, w[1].1) {
                let col = if w[1].0 <= cur { Color32::from_rgb(255, 150, 80) } else { Color32::from_rgb(90, 170, 255) };
                painter.line_segment([a, b], Stroke::new(2.0, col));
            }
        }
        for (f, p) in &screen {
            let Some(p) = p else { continue };
            let col = if *f <= cur { Color32::from_rgb(255, 190, 130) } else { Color32::from_rgb(150, 200, 255) };
            painter.circle_filled(*p, 1.8, col);
        }
        for k in keys {
            if let Some(p) = to(atlas_core::onion::world_matrix_at(&app.scene, id, k).w_axis.truncate()) {
                painter.circle(p, 4.5, Color32::from_rgb(255, 210, 60), Stroke::new(1.2, Color32::BLACK));
            }
        }
        if let Some(p) = to(atlas_core::onion::world_matrix_at(&app.scene, id, cur).w_axis.truncate()) {
            painter.circle_stroke(p, 6.0, Stroke::new(2.0, Color32::WHITE));
        }
    }
}
