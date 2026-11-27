//! Graph Editor: the animation curves (F-curves) of the selected objects.
//! Select and move keys, drag Bezier handles, change interpolation, frame
//! the view, zoom and pan with mouse, trackpad or two fingers. Shares the
//! bottom panel with the timeline ("Timeline / Curves" tabs).

use crate::actions::Act;
use crate::app::App;
use crate::tr;
use atlas_core::anim::{FCurve, Handles, Interp};
use atlas_core::scene::ObjId;
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke};
use std::collections::HashSet;

/// One key of one curve of one object.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct KeyRef {
    pub obj: ObjId,
    pub path: String,
    pub idx: usize,
}

/// Visible range of the graph: frames `x0..x1`, values `y0..y1`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GraphView {
    pub x0: f32,
    pub x1: f32,
    pub y0: f32,
    pub y1: f32,
}

enum Drag {
    /// Moving the selected keys; curves as they were when the drag began.
    Keys { origin: [f32; 2], start: Vec<(ObjId, String, FCurve, Vec<usize>)> },
    Handle { key: KeyRef, left: bool },
    Box { start: Pos2 },
    Pan,
    Scrub,
}

#[derive(Default)]
pub struct GraphState {
    /// The bottom panel shows curves instead of the timeline.
    pub open: bool,
    pub view: Option<GraphView>,
    pub selected: HashSet<KeyRef>,
    /// Curves hidden from the graph (object, property path).
    pub hidden: HashSet<(ObjId, String)>,
    drag: Option<Drag>,
    /// Objects shown last time; the view is re-framed when they change.
    shown: Vec<ObjId>,
}

// ------------------------------------------------------------------ data

/// Curves shown: every keyed property of the selected objects.
fn channels(app: &App) -> Vec<(ObjId, String)> {
    let mut v = Vec::new();
    for &id in app.selection.iter().take(8) {
        if let Some(o) = app.scene.get(id) {
            for (p, c) in &o.action.curves {
                if !c.keys.is_empty() {
                    v.push((id, p.clone()));
                }
            }
        }
    }
    v
}

fn curve<'a>(app: &'a App, obj: ObjId, path: &str) -> Option<&'a FCurve> {
    app.scene.get(obj)?.action.curves.get(path)
}

fn curve_mut<'a>(app: &'a mut App, obj: ObjId, path: &str) -> Option<&'a mut FCurve> {
    app.scene.get_mut(obj)?.action.curves.get_mut(path)
}

/// Axis colors like the viewport gizmo: X red, Y green, Z blue.
pub fn curve_color(path: &str) -> Color32 {
    match path.rsplit_once('.').map(|(_, i)| i) {
        Some("0") => Color32::from_rgb(235, 85, 85),
        Some("1") => Color32::from_rgb(120, 205, 80),
        Some("2") => Color32::from_rgb(85, 145, 245),
        Some("3") => Color32::from_rgb(190, 190, 190),
        _ => Color32::from_rgb(230, 190, 70),
    }
}

/// Readable, translated name of a property path ("location.0" → "X Location").
pub fn channel_label(path: &str) -> String {
    let t = match path {
        "location.0" => tr("X Location"),
        "location.1" => tr("Y Location"),
        "location.2" => tr("Z Location"),
        "rotation.0" => tr("X Rotation"),
        "rotation.1" => tr("Y Rotation"),
        "rotation.2" => tr("Z Rotation"),
        "scale.0" => tr("X Scale"),
        "scale.1" => tr("Y Scale"),
        "scale.2" => tr("Z Scale"),
        "color.0" => tr("Color Red"),
        "color.1" => tr("Color Green"),
        "color.2" => tr("Color Blue"),
        "color.3" => tr("Color Alpha"),
        "emission" => tr("Emission"),
        "power" => tr("Light Power"),
        "fov" => tr("Field of View"),
        other => return other.to_string(),
    };
    t.to_string()
}

/// Is the handle on that side of key `i` used by the curve (Bezier segment)?
fn handle_used(c: &FCurve, i: usize, left: bool) -> bool {
    if left {
        i > 0 && c.keys[i - 1].interp == Interp::Bezier
    } else {
        i + 1 < c.keys.len() && c.keys[i].interp == Interp::Bezier
    }
}

/// Grid spacing: 1, 2 or 5 × 10ⁿ, about `min_px` pixels apart.
fn nice_step(range: f32, px: f32, min_px: f32) -> f32 {
    let raw = (range * min_px / px.max(1.0)).max(1e-6);
    let mag = 10f32.powf(raw.log10().floor());
    [1.0, 2.0, 5.0, 10.0].into_iter().map(|m| m * mag).find(|s| *s >= raw).unwrap_or(10.0 * mag)
}

// ------------------------------------------------------------------ commands

/// Range around a set of (frame, value) points, with a margin.
fn view_around(pts: impl Iterator<Item = [f32; 2]>) -> Option<GraphView> {
    let mut v: Option<GraphView> = None;
    for [f, y] in pts {
        let g = v.get_or_insert(GraphView { x0: f, x1: f, y0: y, y1: y });
        g.x0 = g.x0.min(f);
        g.x1 = g.x1.max(f);
        g.y0 = g.y0.min(y);
        g.y1 = g.y1.max(y);
    }
    let mut g = v?;
    if g.x1 - g.x0 < 10.0 {
        let c = (g.x0 + g.x1) * 0.5;
        (g.x0, g.x1) = (c - 5.0, c + 5.0);
    }
    if g.y1 - g.y0 < 0.2 {
        let c = (g.y0 + g.y1) * 0.5;
        (g.y0, g.y1) = (c - 1.0, c + 1.0);
    }
    let (mx, my) = ((g.x1 - g.x0) * 0.06, (g.y1 - g.y0) * 0.12);
    Some(GraphView { x0: g.x0 - mx, x1: g.x1 + mx, y0: g.y0 - my, y1: g.y1 + my })
}

pub fn frame_all(app: &mut App) {
    app.graph.open = true;
    let mut pts = Vec::new();
    for (id, p) in channels(app) {
        if app.graph.hidden.contains(&(id, p.clone())) {
            continue;
        }
        if let Some(c) = curve(app, id, &p) {
            let (lo, hi) = c.value_range().unwrap_or((0.0, 0.0));
            let (a, b) = (c.keys[0].frame, c.keys[c.keys.len() - 1].frame);
            pts.extend([[a, lo], [b, hi]]);
        }
    }
    app.graph.view = view_around(pts.into_iter()).or(Some(GraphView {
        x0: app.scene.frame_start as f32,
        x1: app.scene.frame_end as f32,
        y0: -1.0,
        y1: 1.0,
    }));
}

pub fn frame_selected(app: &mut App) {
    app.graph.open = true;
    let pts: Vec<[f32; 2]> = app
        .graph
        .selected
        .iter()
        .filter_map(|k| curve(app, k.obj, &k.path)?.keys.get(k.idx).map(|k| [k.frame, k.value]))
        .collect();
    match view_around(pts.into_iter()) {
        Some(v) => app.graph.view = Some(v),
        None => frame_all(app),
    }
}

pub fn select_all(app: &mut App) {
    app.graph.open = true;
    let mut sel = HashSet::new();
    for (id, p) in channels(app) {
        if app.graph.hidden.contains(&(id, p.clone())) {
            continue;
        }
        let n = curve(app, id, &p).map_or(0, |c| c.keys.len());
        sel.extend((0..n).map(|idx| KeyRef { obj: id, path: p.clone(), idx }));
    }
    if sel.len() == app.graph.selected.len() {
        sel.clear(); // second press deselects, like A / Alt+A
    }
    app.graph.selected = sel;
}

/// Apply `f` to every selected key, then refresh the animated values.
fn edit_selected(app: &mut App, label: &str, mut f: impl FnMut(&mut FCurve, usize)) {
    let sel: Vec<KeyRef> = app.graph.selected.iter().cloned().collect();
    for k in &sel {
        if let Some(c) = curve_mut(app, k.obj, &k.path) {
            if k.idx < c.keys.len() {
                f(c, k.idx);
            }
        }
    }
    refresh(app, sel.iter().map(|k| k.obj));
    app.label(label);
}

pub(crate) fn refresh(app: &mut App, ids: impl Iterator<Item = ObjId>) {
    let frame = app.frame;
    let ids: HashSet<ObjId> = ids.collect();
    for id in ids {
        if let Some(o) = app.scene.get_mut(id) {
            o.apply_animation(frame);
        }
    }
}

pub fn set_interp(app: &mut App, i: Interp) {
    edit_selected(app, "Set Interpolation", |c, idx| c.keys[idx].interp = i);
}

pub fn auto_handles(app: &mut App) {
    edit_selected(app, "Auto Handles", |c, idx| c.keys[idx].handles = None);
}

pub fn delete_selected(app: &mut App) {
    let mut by_curve: Vec<(ObjId, String, Vec<usize>)> = Vec::new();
    for k in &app.graph.selected {
        match by_curve.iter_mut().find(|(o, p, _)| *o == k.obj && *p == k.path) {
            Some(e) => e.2.push(k.idx),
            None => by_curve.push((k.obj, k.path.clone(), vec![k.idx])),
        }
    }
    for (obj, path, mut idx) in by_curve {
        idx.sort_unstable();
        if let Some(o) = app.scene.get_mut(obj) {
            if let Some(c) = o.action.curves.get_mut(&path) {
                for i in idx.into_iter().rev() {
                    if i < c.keys.len() {
                        c.keys.remove(i);
                    }
                }
            }
            o.action.curves.retain(|_, c| !c.keys.is_empty());
        }
    }
    let ids: Vec<ObjId> = app.graph.selected.iter().map(|k| k.obj).collect();
    app.graph.selected.clear();
    refresh(app, ids.into_iter());
    app.label("Delete Keyframes");
}

pub fn has_curves(app: &App) -> bool {
    !channels(app).is_empty()
}

// ------------------------------------------------------------------ UI

/// Tool row + channel list + graph. Fills the rest of `ui`.
pub fn show(app: &mut App, ui: &mut egui::Ui, compact: bool) {
    let chans = channels(app);
    // Drop selections that no longer exist (undo, deleted objects, …).
    let valid: HashSet<KeyRef> =
        app.graph.selected.iter().filter(|k| curve(app, k.obj, &k.path).is_some_and(|c| k.idx < c.keys.len())).cloned().collect();
    app.graph.selected = valid;
    let mut objs: Vec<ObjId> = chans.iter().map(|c| c.0).collect();
    objs.dedup();
    if objs != app.graph.shown || app.graph.view.is_none() {
        app.graph.shown = objs;
        if app.graph.drag.is_none() {
            frame_all(app);
        }
    }

    toolbar(app, ui);
    if chans.is_empty() {
        ui.centered_and_justified(|ui| {
            ui.weak(tr("Select an animated object to see its curves (insert keyframes with I)"));
        });
        return;
    }
    // Never wider than what is on screen (a long header row can widen the ui).
    let avail = ui.available_rect_before_wrap().intersect(ui.clip_rect());
    let list_w = if compact { 104.0 } else { 160.0 };
    let list_rect = Rect::from_min_size(avail.min, egui::vec2(list_w, avail.height()));
    let graph_rect = Rect::from_min_max(egui::pos2(avail.min.x + list_w + 4.0, avail.min.y), avail.max);
    ui.scope_builder(egui::UiBuilder::new().max_rect(list_rect), |ui| channel_list(app, ui, &chans));
    graph_area(app, ui, graph_rect, &chans);
    ui.allocate_rect(avail, Sense::hover());
}

fn toolbar(app: &mut App, ui: &mut egui::Ui) {
    ui.horizontal_wrapped(|ui| {
        let tool = |ui: &mut egui::Ui, app: &mut App, a: Act, tip: &str| {
            let r = ui.add_enabled(a.enabled(app), egui::Button::new(format!("{} {}", a.icon(), tr(a.label())))).on_hover_text(tr(tip));
            if r.clicked() {
                a.run(app, ui.ctx());
            }
        };
        tool(ui, app, Act::GraphFrameAll, "Fit every curve in view");
        tool(ui, app, Act::GraphFrameSelected, "Fit the selected keys in view");
        if ui.button("➖").on_hover_text(tr("Zoom out (mouse wheel or pinch)")).clicked() {
            zoom_view(app, 1.25, None);
        }
        if ui.button("➕").on_hover_text(tr("Zoom in (mouse wheel or pinch)")).clicked() {
            zoom_view(app, 0.8, None);
        }
        ui.separator();
        let has = !app.graph.selected.is_empty();
        let current: Option<Interp> = {
            let mut it = app.graph.selected.iter().filter_map(|k| curve(app, k.obj, &k.path)?.keys.get(k.idx).map(|k| k.interp));
            let first = it.next();
            first.filter(|f| it.all(|i| i == *f))
        };
        let text = match current {
            Some(i) => tr(i.name()).to_string(),
            None if has => "—".to_string(),
            None => tr("Interpolation").to_string(),
        };
        ui.add_enabled_ui(has, |ui| {
            egui::ComboBox::from_id_salt("graph_interp")
                .selected_text(text)
                .show_ui(ui, |ui| {
                    for i in Interp::ALL {
                        if ui.selectable_label(current == Some(i), tr(i.name())).clicked() {
                            set_interp(app, i);
                        }
                    }
                })
                .response
                .on_hover_text(tr("How the selected keys blend into the next one"));
        });
        tool(ui, app, Act::GraphAutoHandles, "Make the handles of the selected keys smooth and automatic again");
        tool(ui, app, Act::GraphDeleteKeys, "Delete the selected keys");
        let n = app.graph.selected.len();
        if n > 0 {
            ui.weak(format!("{n} {}", tr("selected")));
        }
    });
}

fn channel_list(app: &mut App, ui: &mut egui::Ui, chans: &[(ObjId, String)]) {
    egui::ScrollArea::vertical().id_salt("graph_channels").auto_shrink([false, false]).show(ui, |ui| {
        let mut last = None;
        for (id, path) in chans {
            if last != Some(*id) {
                last = Some(*id);
                if let Some(o) = app.scene.get(*id) {
                    ui.label(egui::RichText::new(&o.name).strong().size(11.0));
                }
            }
            let key = (*id, path.clone());
            let visible = !app.graph.hidden.contains(&key);
            ui.horizontal(|ui| {
                let col = curve_color(path);
                let (r, resp) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), Sense::click());
                if visible {
                    ui.painter().rect_filled(r.shrink(2.0), 2.0, col);
                } else {
                    ui.painter().rect_stroke(r.shrink(2.0), 2.0, Stroke::new(1.0, col), egui::StrokeKind::Inside);
                }
                if resp.on_hover_text(tr("Show / hide this curve")).clicked() {
                    if visible {
                        app.graph.hidden.insert(key.clone());
                    } else {
                        app.graph.hidden.remove(&key);
                    }
                }
                let sel_all = curve(app, *id, path).is_some_and(|c| (0..c.keys.len()).all(|idx| app.graph.selected.contains(&KeyRef { obj: *id, path: path.clone(), idx })));
                let text = egui::RichText::new(channel_label(path)).size(11.0).color(if visible { col } else { Color32::GRAY });
                if ui.add(egui::Button::selectable(sel_all, text)).on_hover_text(tr("Click to select all keys of this curve")).clicked() {
                    let shift = ui.input(|i| i.modifiers.shift);
                    if !shift {
                        app.graph.selected.clear();
                    }
                    let n = curve(app, *id, path).map_or(0, |c| c.keys.len());
                    app.graph.selected.extend((0..n).map(|idx| KeyRef { obj: *id, path: path.clone(), idx }));
                }
            });
        }
    });
}

fn zoom_view(app: &mut App, factor: f32, around: Option<[f32; 2]>) {
    zoom_xy(app, egui::vec2(factor, factor), around);
}

/// Scale the view by `f` (per axis, > 1 zooms out) around a graph point.
fn zoom_xy(app: &mut App, f: egui::Vec2, around: Option<[f32; 2]>) {
    let Some(v) = app.graph.view.as_mut() else { return };
    let c = around.unwrap_or([(v.x0 + v.x1) * 0.5, (v.y0 + v.y1) * 0.5]);
    let fx = f.x.clamp(0.2, 5.0);
    let fy = f.y.clamp(0.2, 5.0);
    let (nx0, nx1) = (c[0] + (v.x0 - c[0]) * fx, c[0] + (v.x1 - c[0]) * fx);
    let (ny0, ny1) = (c[1] + (v.y0 - c[1]) * fy, c[1] + (v.y1 - c[1]) * fy);
    if (nx1 - nx0) > 2.0 && (nx1 - nx0) < 1e6 {
        (v.x0, v.x1) = (nx0, nx1);
    }
    if (ny1 - ny0) > 1e-3 && (ny1 - ny0) < 1e7 {
        (v.y0, v.y1) = (ny0, ny1);
    }
}

#[derive(Clone, Copy)]
struct Map {
    r: Rect,
    v: GraphView,
}

impl Map {
    fn to_screen(self, f: f32, y: f32) -> Pos2 {
        egui::pos2(
            self.r.min.x + (f - self.v.x0) / (self.v.x1 - self.v.x0) * self.r.width(),
            self.r.max.y - (y - self.v.y0) / (self.v.y1 - self.v.y0) * self.r.height(),
        )
    }
    fn to_graph(self, p: Pos2) -> [f32; 2] {
        [
            self.v.x0 + (p.x - self.r.min.x) / self.r.width() * (self.v.x1 - self.v.x0),
            self.v.y0 + (self.r.max.y - p.y) / self.r.height() * (self.v.y1 - self.v.y0),
        ]
    }
    /// Graph units per screen pixel.
    fn per_px(self) -> egui::Vec2 {
        egui::vec2((self.v.x1 - self.v.x0) / self.r.width(), (self.v.y1 - self.v.y0) / self.r.height())
    }
}

#[derive(Clone)]
enum Hit {
    Key(KeyRef),
    Handle(KeyRef, bool),
}

fn graph_area(app: &mut App, ui: &mut egui::Ui, rect: Rect, chans: &[(ObjId, String)]) {
    if rect.width() < 40.0 || rect.height() < 30.0 {
        return;
    }
    let resp = ui.interact(rect, ui.scope_id().with("graph_area"), Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, ui.visuals().extreme_bg_color);
    let ruler_h = 16.0;
    let plot = Rect::from_min_max(rect.min + egui::vec2(0.0, ruler_h), rect.max);
    let Some(view) = app.graph.view else { return };
    let map = Map { r: plot, v: view };
    let touch = app.prefs.touch;
    let shown: Vec<&(ObjId, String)> = chans.iter().filter(|k| !app.graph.hidden.contains(*k)).collect();

    // Frames outside the scene range are shaded.
    let (s, e) = (app.scene.frame_start as f32, app.scene.frame_end as f32);
    let xs = map.to_screen(s, 0.0).x.clamp(plot.min.x, plot.max.x);
    let xe = map.to_screen(e, 0.0).x.clamp(plot.min.x, plot.max.x);
    let shade = Color32::from_black_alpha(50);
    painter.rect_filled(Rect::from_min_max(plot.min, egui::pos2(xs, plot.max.y)), 0.0, shade);
    painter.rect_filled(Rect::from_min_max(egui::pos2(xe, plot.min.y), plot.max), 0.0, shade);

    // Grid + labels.
    let grid = Stroke::new(1.0, Color32::from_white_alpha(12));
    let label = |p: Pos2, a: egui::Align2, t: String| painter.text(p, a, t, egui::FontId::proportional(10.0), Color32::GRAY);
    let fx = nice_step(view.x1 - view.x0, plot.width(), 50.0).max(1.0);
    let mut f = (view.x0 / fx).floor() * fx;
    while f <= view.x1 {
        let x = map.to_screen(f, 0.0).x;
        painter.line_segment([egui::pos2(x, plot.min.y), egui::pos2(x, plot.max.y)], grid);
        label(egui::pos2(x, rect.min.y + 1.0), egui::Align2::CENTER_TOP, format!("{}", f as i32));
        f += fx;
    }
    let fy = nice_step(view.y1 - view.y0, plot.height(), 28.0);
    let mut y = (view.y0 / fy).floor() * fy;
    while y <= view.y1 {
        let py = map.to_screen(0.0, y).y;
        let st = if y.abs() < fy * 0.01 { Stroke::new(1.0, Color32::from_white_alpha(30)) } else { grid };
        painter.line_segment([egui::pos2(plot.min.x, py), egui::pos2(plot.max.x, py)], st);
        let t = if fy >= 1.0 { format!("{}", y.round() as i64) } else { format!("{:.*}", (-fy.log10().floor()) as usize, y) };
        label(egui::pos2(plot.min.x + 3.0, py - 1.0), egui::Align2::LEFT_BOTTOM, t);
        y += fy;
    }

    // Curves (sampled, so every interpolation draws exactly as it plays).
    let step_px = 2.0;
    let n = (plot.width() / step_px) as usize;
    for (id, path) in &shown {
        let Some(c) = curve(app, *id, path) else { continue };
        let col = curve_color(path);
        let pts: Vec<Pos2> = (0..=n)
            .map(|i| {
                let x = plot.min.x + i as f32 * step_px;
                let f = map.to_graph(egui::pos2(x, 0.0))[0];
                map.to_screen(f, c.eval(f).unwrap_or(0.0))
            })
            .collect();
        painter.add(egui::Shape::line(pts, Stroke::new(1.6, col)));
    }

    // Keys and the handles of selected keys.
    let mouse = ui.ctx().pointer_latest_pos();
    let key_r = if touch { 6.0 } else { 4.0 };
    let hit_r = if touch { 18.0 } else { 8.0 };
    let probe = ui.input(|i| i.pointer.press_origin()).filter(|_| resp.drag_started()).or(mouse);
    let mut hit: Option<(f32, Hit)> = None;
    let mut consider = |d: f32, h: Hit| {
        if d < hit_r && hit.as_ref().is_none_or(|(best, _)| d < *best) {
            hit = Some((d, h));
        }
    };
    for (id, path) in &shown {
        let Some(c) = curve(app, *id, path) else { continue };
        for (idx, k) in c.keys.iter().enumerate() {
            let kr = KeyRef { obj: *id, path: path.clone(), idx };
            let p = map.to_screen(k.frame, k.value);
            let sel = app.graph.selected.contains(&kr);
            if sel {
                let (l, r) = c.handles_at(idx);
                for (left, h) in [(true, l), (false, r)] {
                    if !handle_used(c, idx, left) {
                        continue;
                    }
                    let hp = map.to_screen(k.frame + h[0], k.value + h[1]);
                    let hc = if k.handles.is_some() { Color32::from_rgb(255, 200, 120) } else { Color32::from_gray(200) };
                    painter.line_segment([p, hp], Stroke::new(1.0, hc));
                    painter.circle(hp, key_r * 0.8, Color32::from_gray(30), Stroke::new(1.2, hc));
                    if let Some(m) = probe {
                        consider(m.distance(hp) * 0.9, Hit::Handle(kr.clone(), left));
                    }
                }
            }
            let (fill, stroke) = if sel { (Color32::from_rgb(255, 160, 40), Color32::WHITE) } else { (Color32::from_gray(20), Color32::from_gray(220)) };
            painter.circle(p, key_r, fill, Stroke::new(1.2, stroke));
            if let Some(m) = probe {
                consider(m.distance(p), Hit::Key(kr));
            }
        }
    }

    let hit: Option<Hit> = hit.map(|h| h.1);

    // Playhead.
    let px = map.to_screen(app.frame, 0.0).x;
    if (rect.min.x..=rect.max.x).contains(&px) {
        let blue = Color32::from_rgb(80, 140, 230);
        painter.line_segment([egui::pos2(px, rect.min.y), egui::pos2(px, rect.max.y)], Stroke::new(2.0, blue));
        painter.rect_filled(Rect::from_center_size(egui::pos2(px, rect.min.y + 7.0), egui::vec2(30.0, 14.0)), 3.0, blue);
        painter.text(egui::pos2(px, rect.min.y + 7.0), egui::Align2::CENTER_CENTER, (app.frame as i32).to_string(), egui::FontId::proportional(10.0), Color32::WHITE);
    }

    // ---------------------------------------------------------- input
    let (mods, scroll, zoom, multi, middle) =
        ui.input(|i| (i.modifiers, i.smooth_scroll_delta(), i.zoom_delta(), i.multi_touch(), i.pointer.middle_down()));
    let hovered = resp.hovered() || resp.dragged();
    if hovered {
        let at = mouse.map(|m| map.to_graph(m));
        if let Some(mt) = multi {
            // Two fingers: pan, pinch zooms each axis on its own.
            app.graph.drag = None;
            let d = mt.translation_delta * map.per_px();
            if let Some(v) = app.graph.view.as_mut() {
                v.x0 -= d.x;
                v.x1 -= d.x;
                v.y0 += d.y;
                v.y1 += d.y;
            }
            let z = mt.zoom_delta_2d;
            zoom_xy(app, egui::vec2(1.0 / z.x.max(0.01), 1.0 / z.y.max(0.01)), Some(map.to_graph(mt.center_pos)));
        } else {
            if zoom != 1.0 {
                zoom_view(app, 1.0 / zoom, at);
            }
            if scroll.y != 0.0 {
                let f = (-scroll.y * 0.004).exp();
                // Ctrl: time only · Shift: values only · plain wheel: both.
                let fxy = if mods.command { egui::vec2(f, 1.0) } else if mods.shift { egui::vec2(1.0, f) } else { egui::vec2(f, f) };
                zoom_xy(app, fxy, at);
            }
            if scroll.x != 0.0 {
                let d = scroll.x * map.per_px().x;
                if let Some(v) = app.graph.view.as_mut() {
                    v.x0 -= d;
                    v.x1 -= d;
                }
            }
        }
    }

    if resp.drag_started() && multi.is_none() {
        let origin = probe.unwrap_or(plot.center());
        app.graph.drag = Some(if middle || resp.dragged_by(egui::PointerButton::Secondary) {
            Drag::Pan
        } else if origin.y < plot.min.y {
            Drag::Scrub
        } else {
            match hit.clone() {
                Some(Hit::Handle(k, left)) => Drag::Handle { key: k, left },
                Some(Hit::Key(k)) => {
                    if !app.graph.selected.contains(&k) {
                        if !mods.shift {
                            app.graph.selected.clear();
                        }
                        app.graph.selected.insert(k);
                    }
                    start_key_drag(app, map.to_graph(origin))
                }
                None if touch => Drag::Pan,
                None => Drag::Box { start: origin },
            }
        });
    }

    if let (Some(drag), Some(m)) = (app.graph.drag.take(), mouse) {
        let keep = resp.dragged();
        let delta = ui.input(|i| i.pointer.delta());
        match &drag {
            Drag::Pan => {
                let d = delta * map.per_px();
                if let Some(v) = app.graph.view.as_mut() {
                    v.x0 -= d.x;
                    v.x1 -= d.x;
                    v.y0 += d.y;
                    v.y1 += d.y;
                }
            }
            Drag::Scrub => app.set_frame(map.to_graph(m)[0].round()),
            Drag::Keys { origin, start } => {
                let g = map.to_graph(m);
                let df = (g[0] - origin[0]).round();
                let mut dv = g[1] - origin[1];
                if mods.command {
                    let st = nice_step(view.y1 - view.y0, plot.height(), 28.0) * 0.1;
                    dv = (dv / st).round() * st;
                }
                let mut ids = Vec::new();
                for (obj, path, orig, sel) in start {
                    let mut c = orig.clone();
                    for &i in sel {
                        c.keys[i].frame += df;
                        c.keys[i].value += dv;
                    }
                    let order = c.sort_keys();
                    if let Some(cur) = curve_mut(app, *obj, path) {
                        *cur = c;
                    }
                    app.graph.selected.retain(|k| !(k.obj == *obj && k.path == *path));
                    app.graph.selected.extend(sel.iter().map(|&i| KeyRef { obj: *obj, path: path.clone(), idx: order[i] }));
                    ids.push(*obj);
                }
                refresh(app, ids.into_iter());
                app.label("Move Keyframes");
            }
            Drag::Handle { key, left } => {
                let g = map.to_graph(m);
                let free = mods.alt;
                if let Some(c) = curve_mut(app, key.obj, &key.path) {
                    if let Some(k) = c.keys.get(key.idx).copied() {
                        let (l, r) = c.handles_at(key.idx);
                        let mut h = Handles { left: l, right: r };
                        let mut off = [g[0] - k.frame, g[1] - k.value];
                        if *left {
                            off[0] = off[0].min(-0.01);
                        } else {
                            off[0] = off[0].max(0.01);
                        }
                        let other = if *left { h.right } else { h.left };
                        // Aligned: the other handle stays on the same line (smooth key).
                        let aligned = if free { other } else {
                            let s = other[0].abs() / off[0].abs();
                            [-off[0] * s, -off[1] * s]
                        };
                        if *left {
                            (h.left, h.right) = (off, aligned);
                        } else {
                            (h.right, h.left) = (off, aligned);
                        }
                        c.keys[key.idx].handles = Some(h);
                    }
                }
                refresh(app, std::iter::once(key.obj));
                app.label("Move Handle");
            }
            Drag::Box { start } => {
                let r = Rect::from_two_pos(*start, m);
                painter.rect(r, 0.0, Color32::from_rgba_unmultiplied(80, 140, 230, 30), Stroke::new(1.0, Color32::from_rgb(80, 140, 230)), egui::StrokeKind::Inside);
                if !keep {
                    if !mods.shift {
                        app.graph.selected.clear();
                    }
                    let mut inside = Vec::new();
                    for (id, path) in &shown {
                        let Some(c) = curve(app, *id, path) else { continue };
                        for (idx, k) in c.keys.iter().enumerate() {
                            if r.contains(map.to_screen(k.frame, k.value)) {
                                inside.push(KeyRef { obj: *id, path: path.clone(), idx });
                            }
                        }
                    }
                    app.graph.selected.extend(inside);
                }
            }
        }
        if keep {
            app.graph.drag = Some(drag);
        }
    }

    if resp.clicked() {
        let at = resp.interact_pointer_pos().or(mouse).unwrap_or(plot.center());
        if at.y < plot.min.y {
            app.set_frame(map.to_graph(at)[0].round());
        } else {
            match hit.clone() {
                Some(Hit::Key(k)) | Some(Hit::Handle(k, _)) => {
                    if mods.shift {
                        if !app.graph.selected.remove(&k) {
                            app.graph.selected.insert(k);
                        }
                    } else {
                        app.graph.selected.clear();
                        app.graph.selected.insert(k);
                    }
                }
                None if !mods.shift => app.graph.selected.clear(),
                None => {}
            }
        }
    }
    if resp.double_clicked() && hit.is_none() {
        frame_all(app);
    }

    let tip = if touch {
        tr("Tap a key to select it · drag keys or handles to move them · one finger pans, pinch zooms")
    } else {
        tr("Click a key to select (Shift adds) · drag to move keys or handles (Alt: one handle) · drag empty space to box select · wheel zooms (Ctrl: time, Shift: values) · middle or right drag pans · double-click frames all")
    };
    resp.on_hover_text(tip).context_menu(|ui| {
        let has = !app.graph.selected.is_empty();
        ui.add_enabled_ui(has, |ui| {
            ui.menu_button(tr("Interpolation"), |ui| {
                for i in Interp::ALL {
                    if ui.button(tr(i.name())).clicked() {
                        set_interp(app, i);
                        ui.close();
                    }
                }
            });
        });
        for a in [Act::GraphAutoHandles, Act::GraphDeleteKeys, Act::GraphSelectAll, Act::GraphFrameSelected, Act::GraphFrameAll] {
            crate::panels::act_button(ui, app, a, true);
        }
    });
}

fn start_key_drag(app: &App, origin: [f32; 2]) -> Drag {
    let mut start: Vec<(ObjId, String, FCurve, Vec<usize>)> = Vec::new();
    for k in &app.graph.selected {
        let Some(c) = curve(app, k.obj, &k.path) else { continue };
        match start.iter_mut().find(|(o, p, _, _)| *o == k.obj && *p == k.path) {
            Some(e) => e.3.push(k.idx),
            None => start.push((k.obj, k.path.clone(), c.clone(), vec![k.idx])),
        }
    }
    Drag::Keys { origin, start }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nice_steps() {
        assert_eq!(nice_step(100.0, 1000.0, 50.0), 5.0);
        assert_eq!(nice_step(1.0, 100.0, 30.0), 0.5);
        assert!((nice_step(0.01, 100.0, 30.0) - 0.005).abs() < 1e-6);
    }

    #[test]
    fn framing_adds_margin_and_minimum_size() {
        let v = view_around([[10.0, 2.0], [10.0, 2.0]].into_iter()).unwrap();
        assert!(v.x0 < 5.0 && v.x1 > 15.0 && v.y0 < 1.0 && v.y1 > 3.0);
        assert!(view_around(std::iter::empty()).is_none());
    }

    #[test]
    fn screen_mapping_round_trips() {
        let m = Map { r: Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(200.0, 100.0)), v: GraphView { x0: 0.0, x1: 50.0, y0: -1.0, y1: 1.0 } };
        let p = m.to_screen(25.0, 0.5);
        let g = m.to_graph(p);
        assert!((g[0] - 25.0).abs() < 1e-4 && (g[1] - 0.5).abs() < 1e-4);
        assert!(m.to_screen(0.0, 1.0).y < m.to_screen(0.0, -1.0).y, "values grow upwards");
    }

    #[test]
    fn channel_names_and_colors() {
        assert_eq!(channel_label("unknown.path"), "unknown.path");
        assert_ne!(curve_color("location.0"), curve_color("location.1"));
    }
}
