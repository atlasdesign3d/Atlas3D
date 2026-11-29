//! Scene panel: collections, objects, drag & drop, filter, context menus and
//! the collection picker window (M / collection instances).

use crate::actions::Act;
use crate::app::{App, ColPick, Mode};
use crate::panels::act_button;
use crate::theme::ACCENT;
use crate::tr;
use atlas_core::scene::*;
use eframe::egui::{self, Color32, RichText, Sense};
use std::collections::HashMap;

/// What a row drags around.
#[derive(Clone)]
enum Drag {
    Obj(ObjId),
    Col(String),
}

/// Where something is dropped.
#[derive(Clone)]
enum Target {
    Root,
    Col(String),
    Obj(ObjId),
}

enum Row {
    Root,
    Col(String, usize),
    Obj(ObjId, usize),
}

/// The collection an object really lives in ("" = scene root).
fn eff_col<'a>(s: &Scene, o: &'a Object) -> &'a str {
    if s.collection(&o.collection).is_some() {
        &o.collection
    } else {
        ""
    }
}

/// Every collection in tree order with its depth.
pub fn collection_flat(s: &Scene) -> Vec<(String, usize)> {
    fn walk(s: &Scene, parent: Option<&str>, depth: usize, out: &mut Vec<(String, usize)>) {
        if depth > 32 {
            return;
        }
        for c in s.child_collections(parent) {
            if out.iter().any(|(n, _)| *n == c.name) {
                continue;
            }
            out.push((c.name.clone(), depth));
            walk(s, Some(&c.name), depth + 1, out);
        }
    }
    let mut out = Vec::new();
    walk(s, None, 0, &mut out);
    out
}

fn build_rows(app: &App) -> Vec<Row> {
    let s = &app.scene;
    let filter = app.ui_state.outliner_filter.trim().to_lowercase();
    let mut rows = Vec::new();
    if !filter.is_empty() {
        for (n, _) in collection_flat(s) {
            if n.to_lowercase().contains(&filter) {
                rows.push(Row::Col(n, 0));
            }
        }
        for o in &s.objects {
            if o.name.to_lowercase().contains(&filter) {
                rows.push(Row::Obj(o.id, 0));
            }
        }
        return rows;
    }
    let col_of: HashMap<ObjId, &str> = s.objects.iter().map(|o| (o.id, eff_col(s, o))).collect();
    let mut kids: HashMap<ObjId, Vec<ObjId>> = HashMap::new();
    for o in &s.objects {
        if let Some(p) = o.parent {
            kids.entry(p).or_default().push(o.id);
        }
    }
    fn objs(s: &Scene, col: &str, depth: usize, col_of: &HashMap<ObjId, &str>, kids: &HashMap<ObjId, Vec<ObjId>>, rows: &mut Vec<Row>) {
        fn rec(id: ObjId, col: &str, depth: usize, col_of: &HashMap<ObjId, &str>, kids: &HashMap<ObjId, Vec<ObjId>>, rows: &mut Vec<Row>) {
            if depth > 64 {
                return;
            }
            rows.push(Row::Obj(id, depth));
            for k in kids.get(&id).into_iter().flatten() {
                if col_of.get(k) == Some(&col) {
                    rec(*k, col, depth + 1, col_of, kids, rows);
                }
            }
        }
        for o in s.objects.iter().filter(|o| col_of.get(&o.id) == Some(&col)) {
            // Roots of this collection: no parent, or the parent lives elsewhere.
            if o.parent.is_none_or(|p| col_of.get(&p) != Some(&col)) {
                rec(o.id, col, depth, col_of, kids, rows);
            }
        }
    }
    fn cols(app: &App, parent: Option<&str>, depth: usize, col_of: &HashMap<ObjId, &str>, kids: &HashMap<ObjId, Vec<ObjId>>, rows: &mut Vec<Row>) {
        if depth > 32 {
            return;
        }
        for c in app.scene.child_collections(parent) {
            rows.push(Row::Col(c.name.clone(), depth));
            if !app.ui_state.col_collapsed.contains(&c.name) {
                cols(app, Some(&c.name), depth + 1, col_of, kids, rows);
                objs(&app.scene, &c.name, depth + 1, col_of, kids, rows);
            }
        }
    }
    if s.collections.is_empty() {
        objs(s, "", 0, &col_of, &kids, &mut rows);
    } else {
        rows.push(Row::Root);
        cols(app, None, 1, &col_of, &kids, &mut rows);
        objs(s, "", 1, &col_of, &kids, &mut rows);
    }
    rows
}

/// Objects a drag moves: the whole selection if the dragged one is in it.
fn drag_ids(app: &App, id: ObjId) -> Vec<ObjId> {
    if app.selection.contains(&id) {
        app.selection.clone()
    } else {
        vec![id]
    }
}

fn can_drop(app: &App, d: &Drag, t: &Target) -> bool {
    match (d, t) {
        (Drag::Obj(a), Target::Obj(b)) => a != b,
        (Drag::Obj(_), Target::Col(_) | Target::Root) => true,
        (Drag::Col(a), Target::Col(b)) => a != b && !app.scene.is_collection_ancestor(a, b),
        (Drag::Col(_), Target::Root) => true,
        _ => false,
    }
}

fn drop_on(app: &mut App, d: &Drag, t: &Target) {
    if !can_drop(app, d, t) {
        return;
    }
    match (d, t) {
        (Drag::Obj(id), Target::Obj(target)) => {
            let mut refused = false;
            for i in drag_ids(app, *id) {
                if i != *target && app.scene.get(i).is_some_and(|o| !o.locked) && !app.scene.set_parent(i, Some(*target)) {
                    refused = true;
                }
            }
            if refused {
                app.toast(tr("Some objects could not be parented (loop)"));
            }
            app.label("Parent to Active");
        }
        (Drag::Obj(id), Target::Col(c)) => {
            let ids = drag_ids(app, *id);
            app.move_to_collection(&ids, c);
        }
        (Drag::Obj(id), Target::Root) => {
            let ids = drag_ids(app, *id);
            for i in &ids {
                app.scene.set_parent(*i, None);
            }
            app.move_to_collection(&ids, "");
        }
        (Drag::Col(c), Target::Col(t)) => {
            app.scene.set_collection_parent(c, Some(t.clone()));
            app.label("Move to Collection");
        }
        (Drag::Col(c), Target::Root) => {
            app.scene.set_collection_parent(c, None);
            app.label("Move to Collection");
        }
        _ => {}
    }
}

/// Highlight a row while something that can be dropped on it hovers.
fn drop_zone(ui: &egui::Ui, app: &mut App, r: &egui::Response, target: Target) {
    if let Some(p) = r.dnd_hover_payload::<Drag>() {
        if can_drop(app, &p, &target) {
            ui.painter().rect_stroke(r.rect.expand(1.0), 3.0, egui::Stroke::new(2.0, ACCENT), egui::StrokeKind::Inside);
        }
    }
    if let Some(p) = r.dnd_release_payload::<Drag>() {
        drop_on(app, &p, &target);
    }
}

/// Name tag that follows the pointer while dragging.
fn drag_ghost(app: &App, ui: &egui::Ui) {
    let Some(p) = egui::DragAndDrop::payload::<Drag>(ui.ctx()) else { return };
    let Some(pos) = ui.ctx().pointer_latest_pos() else { return };
    let name = match &*p {
        Drag::Obj(id) => app.scene.get(*id).map(|o| format!("{} {}", o.icon(), o.name)),
        Drag::Col(c) => Some(format!("🗀 {c}")),
    };
    let Some(name) = name else { return };
    let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("outliner_drag_ghost"));
    let painter = ui.ctx().layer_painter(layer);
    let rect = painter.text(pos + egui::vec2(14.0, 10.0), egui::Align2::LEFT_TOP, name, egui::FontId::proportional(14.0), Color32::WHITE);
    painter.rect_filled(rect.expand(3.0), 4.0, Color32::from_black_alpha(200));
}

/// Whether a row of height `h` starting at `top` lies completely outside the
/// visible band (with one row of margin so scrolling never shows a gap).
fn row_is_hidden(top: f32, h: f32, clip_top: f32, clip_bottom: f32) -> bool {
    top + h < clip_top - h || top > clip_bottom + h
}

/// Microseconds spent drawing the list on the last frame (high bits) and how
/// many rows were really drawn (low 24 bits); read by the developer bench.
static LAST_DRAW: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// `(microseconds, rows drawn)` of the last outliner frame.
pub fn last_draw() -> (u64, usize) {
    let v = LAST_DRAW.load(std::sync::atomic::Ordering::Relaxed);
    (v >> 24, (v & 0xff_ffff) as usize)
}

pub fn outliner(app: &mut App, ui: &mut egui::Ui) {
    let touch = app.prefs.touch;
    // Search + new collection.
    ui.horizontal(|ui| {
        ui.label("🔍");
        let w = (ui.available_width() - 40.0).max(60.0);
        let te = egui::TextEdit::singleline(&mut app.ui_state.outliner_filter).hint_text(tr("Filter objects and collections")).desired_width(w);
        ui.add(te);
        if !app.ui_state.outliner_filter.is_empty() && ui.small_button("✖").on_hover_text(tr("Clear filter")).clicked() {
            app.ui_state.outliner_filter.clear();
        }
        if ui.button("🗀+").on_hover_text(tr("New Collection")).clicked() {
            app.new_collection(None, None);
        }
    });
    if touch {
        ui.spacing_mut().interact_size.y = 32.0;
    }
    let timer = std::time::Instant::now(); // includes building the row list
    let rows = build_rows(app);
    let users: HashMap<usize, usize> = {
        let mut m = HashMap::new();
        for o in &app.scene.objects {
            if let Some(r) = o.mesh_ref() {
                *m.entry(r.ptr()).or_insert(0) += 1;
            }
        }
        m
    };
    // Only the rows inside the visible part are drawn; the others are empty
    // space of the same height (measured on the first row of each kind), so
    // thousands of objects cost the same per frame as a few dozen.
    let clip = ui.clip_rect();
    let virtualise = std::env::var_os("ATLAS_OUTLINER_FULL").is_none();
    let mut heights: [Option<f32>; 3] = [None; 3];
    let mut drawn = 0usize;
    for row in rows {
        let kind = match row {
            Row::Root => 0,
            Row::Col(..) => 1,
            Row::Obj(..) => 2,
        };
        let top = ui.cursor().top();
        if let Some(h) = heights[kind].filter(|_| virtualise) {
            if row_is_hidden(top, h, clip.top(), clip.bottom()) {
                ui.add_space(h);
                continue;
            }
        }
        match row {
            Row::Root => root_row(app, ui),
            Row::Col(name, depth) => collection_row(app, ui, &name, depth),
            Row::Obj(id, depth) => object_row(app, ui, id, depth, &users),
        }
        drawn += 1;
        if heights[kind].is_none() && virtualise {
            let h = ui.cursor().top() - top;
            if h > 1.0 {
                heights[kind] = Some(h);
            }
        }
    }
    LAST_DRAW.store(((timer.elapsed().as_micros() as u64) << 24) | drawn.min(0xff_ffff) as u64, std::sync::atomic::Ordering::Relaxed);
    drag_ghost(app, ui);
    if app.scene.objects.is_empty() && app.scene.collections.is_empty() {
        ui.label(RichText::new(tr("The scene is empty. Use ➕ Add to create an object.")).weak());
    }
}

fn root_row(app: &mut App, ui: &mut egui::Ui) {
    let active = app.ui_state.active_col.is_empty();
    ui.horizontal(|ui| {
        let mut text = RichText::new(format!("▣ {}", tr("Scene Collection")));
        if active {
            text = text.strong();
        }
        let r = ui.add(egui::Button::selectable(active, text).frame_when_inactive(false));
        if r.clicked() {
            app.ui_state.active_col.clear();
        }
        r.clone().on_hover_text(tr("New objects go into the active collection · drop here to take things out of collections"));
        drop_zone(ui, app, &r, Target::Root);
    });
}

fn collection_row(app: &mut App, ui: &mut egui::Ui, name: &str, depth: usize) {
    let Some(col) = app.scene.collection(name).cloned() else { return };
    let collapsed = app.ui_state.col_collapsed.contains(name);
    let active = app.ui_state.active_col == name;
    let dim = col.excluded || !col.visible;
    let count = app.scene.objects.iter().filter(|o| o.collection == name).count();
    let touch = app.prefs.touch;
    ui.horizontal(|ui| {
        ui.add_space(depth as f32 * 14.0);
        let arrow = if collapsed { "▶" } else { "⏷" };
        let min = if touch { egui::vec2(28.0, 28.0) } else { egui::vec2(18.0, 18.0) };
        if ui.add(egui::Button::new(arrow).frame(false).min_size(min)).on_hover_text(tr("Fold / unfold")).clicked() {
            if collapsed {
                app.ui_state.col_collapsed.remove(name);
            } else {
                app.ui_state.col_collapsed.insert(name.to_string());
            }
        }
        if let Some((old, buf)) = &mut app.ui_state.rename_col {
            if old == name {
                let r = ui.text_edit_singleline(buf);
                r.request_focus();
                let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
                if esc {
                    app.ui_state.rename_col = None;
                } else if r.lost_focus() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    let n = buf.trim().to_string();
                    app.ui_state.rename_col = None;
                    app.rename_collection(name, &n);
                }
                return;
            }
        }
        if touch {
            let h = ui.add(egui::Label::new("☰").sense(Sense::drag())).on_hover_text(tr("Drag to move"));
            h.dnd_set_drag_payload(Drag::Col(name.to_string()));
        }
        let mut text = RichText::new(format!("🗀 {name}"));
        if active {
            text = text.color(Color32::from_rgb(255, 175, 70)).strong();
        }
        if dim {
            text = text.weak();
        }
        let sense = if touch { Sense::click() } else { Sense::click_and_drag() };
        let r = ui.add(egui::Button::selectable(active, text).frame_when_inactive(false).sense(sense));
        r.dnd_set_drag_payload(Drag::Col(name.to_string()));
        if r.clicked() {
            app.ui_state.active_col = name.to_string();
        }
        if r.double_clicked() {
            app.ui_state.rename_col = Some((name.to_string(), name.to_string()));
        }
        if count > 0 {
            ui.label(RichText::new(format!("{count}")).weak().small());
        }
        let r = r.on_hover_text(tr("Click to make active · double-click to rename · drag objects here"));
        drop_zone(ui, app, &r, Target::Col(name.to_string()));
        r.context_menu(|ui| collection_menu(app, ui, name));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let (mut inc, mut rend, mut vis) = (!col.excluded, col.render, col.visible);
            let ic = if inc { "☑" } else { "☐" };
            let a = ui.toggle_value(&mut inc, ic).on_hover_text(tr("Include in the scene (uncheck to exclude it)")).changed();
            let b = ui.toggle_value(&mut rend, "📷").on_hover_text(tr("Show in renders")).changed();
            let ic = if vis { "👁" } else { "—" };
            let c = ui.toggle_value(&mut vis, ic).on_hover_text(tr("Show in viewport")).changed();
            if a || b || c {
                if let Some(cm) = app.scene.collection_mut(name) {
                    cm.excluded = !inc;
                    cm.render = rend;
                    cm.visible = vis;
                }
                let s = &app.scene;
                let keep: Vec<ObjId> = app.selection.iter().copied().filter(|id| s.get(*id).is_some_and(|o| s.is_obj_visible(o))).collect();
                app.selection = keep;
                app.label("Collection Visibility");
            }
        });
    });
}

fn collection_menu(app: &mut App, ui: &mut egui::Ui, name: &str) {
    if ui.button(format!("✏  {}", tr("Rename"))).clicked() {
        app.ui_state.rename_col = Some((name.to_string(), name.to_string()));
        ui.close();
    }
    if ui.button(format!("🗀  {}", tr("New Collection"))).clicked() {
        app.new_collection(None, Some(name.to_string()));
        ui.close();
    }
    if ui.button(format!("📦  {}", tr("Add Instance"))).clicked() {
        app.ui_state.active_col = name.to_string();
        app.add_collection_instance(name);
        ui.close();
    }
    if ui.button(format!("⬚  {}", tr("Select Objects"))).clicked() {
        let tree = app.scene.collection_tree(name);
        let s = &app.scene;
        let ids: Vec<ObjId> = s.objects.iter().filter(|o| tree.contains(&o.collection) && !o.locked && s.is_obj_visible(o)).map(|o| o.id).collect();
        app.selection = ids;
        ui.close();
    }
    let can_move = !app.selection.is_empty() && app.mode == Mode::Object;
    if ui.add_enabled(can_move, egui::Button::new(format!("➡  {}", tr("Move Selection Here")))).clicked() {
        let ids = app.selection.clone();
        app.move_to_collection(&ids, name);
        ui.close();
    }
    ui.separator();
    if ui.button(format!("🗑  {}", tr("Delete Collection"))).on_hover_text(tr("Its objects move to the parent collection")).clicked() {
        app.delete_collection(name, false);
        ui.close();
    }
    if ui.button(format!("🗑  {}", tr("Delete Collection and Objects"))).clicked() {
        app.delete_collection(name, true);
        ui.close();
    }
}

fn object_row(app: &mut App, ui: &mut egui::Ui, id: ObjId, depth: usize, users: &HashMap<usize, usize>) {
    let Some(o) = app.scene.get(id) else { return };
    let (name, icon, mut visible, mut render, mut locked) = (o.name.clone(), o.icon(), o.visible, o.render, o.locked);
    let shared = o.mesh_ref().map_or(0, |m| users.get(&m.ptr()).copied().unwrap_or(0));
    let dim = !app.scene.is_obj_visible(o) || !visible;
    let is_cam = app.scene.active_camera == Some(id);
    let selected = app.selection.contains(&id);
    let active = app.active() == Some(id);
    let touch = app.prefs.touch;
    ui.horizontal(|ui| {
        ui.add_space(depth as f32 * 14.0 + if app.scene.collections.is_empty() { 0.0 } else { 16.0 });
        if let Some((rid, buf)) = &mut app.ui_state.rename {
            if *rid == id {
                let r = ui.text_edit_singleline(buf);
                r.request_focus();
                let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
                if esc {
                    app.ui_state.rename = None;
                } else if r.lost_focus() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    let n = buf.trim().to_string();
                    app.ui_state.rename = None;
                    if !n.is_empty() && n != name {
                        let unique = app.scene.unique_name(&n);
                        if let Some(o) = app.scene.get_mut(id) {
                            o.name = unique;
                        }
                        app.label("Rename");
                    }
                }
                return;
            }
        }
        if touch {
            // A fingertip dragging a row would scroll the list: drag by the handle.
            let h = ui.add(egui::Label::new("☰").sense(Sense::drag())).on_hover_text(tr("Drag to move"));
            h.dnd_set_drag_payload(Drag::Obj(id));
        }
        let mut text = RichText::new(format!("{icon} {name}{}", if is_cam { " 🎥" } else { "" }));
        if active {
            text = text.color(Color32::from_rgb(255, 175, 70)).strong();
        } else if selected {
            text = text.color(Color32::from_rgb(240, 130, 40));
        }
        if dim {
            text = text.weak();
        }
        let sense = if touch { Sense::click() } else { Sense::click_and_drag() };
        let r = ui.add(egui::Button::selectable(selected, text).frame_when_inactive(false).sense(sense));
        r.dnd_set_drag_payload(Drag::Obj(id));
        if r.clicked() {
            if app.mode == Mode::Edit {
                app.set_object_mode();
            }
            if ui.input(|i| i.modifiers.shift || i.modifiers.command) {
                app.toggle_select(id);
            } else {
                app.select_only(id);
            }
            if let Some(c) = app.scene.get(id).map(|o| o.collection.clone()).filter(|c| app.scene.collection(c).is_some()) {
                app.ui_state.active_col = c;
            }
        }
        if r.double_clicked() {
            app.ui_state.rename = Some((id, name.clone()));
        }
        if r.secondary_clicked() && !selected {
            app.select_only(id);
        }
        if shared > 1 {
            ui.label(RichText::new(format!("×{shared}")).weak().small()).on_hover_text(format!("{} {shared} {}", tr("Mesh shared by"), tr("objects (linked duplicates)")));
        }
        let r = r.on_hover_text(tr("Click to select · Shift+click to add · double-click to rename · drag onto another object to parent, onto a collection to move"));
        drop_zone(ui, app, &r, Target::Obj(id));
        r.context_menu(|ui| object_menu(app, ui, id));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let changed_l = { let ic = if locked { "🔒" } else { "🔓" }; ui.toggle_value(&mut locked, ic) }.on_hover_text(tr("Lock (cannot be selected or moved)")).changed();
            let changed_r = ui.toggle_value(&mut render, "📷").on_hover_text(tr("Show in renders")).changed();
            let changed_v = { let ic = if visible { "👁" } else { "—" }; ui.toggle_value(&mut visible, ic) }.on_hover_text(tr("Show in viewport")).changed();
            if changed_l || changed_r || changed_v {
                if let Some(o) = app.scene.get_mut(id) {
                    o.locked = locked;
                    o.render = render;
                    o.visible = visible;
                }
                if !visible || locked {
                    app.selection.retain(|&x| x != id);
                }
                app.label("Visibility");
            }
        });
    });
}

fn object_menu(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    if !app.selection.contains(&id) {
        app.select_only(id);
    }
    for a in [Act::Rename, Act::Duplicate, Act::DuplicateLinked, Act::Delete] {
        act_button(ui, app, a, true);
    }
    ui.separator();
    ui.menu_button(format!("🗀  {}", tr("Move to Collection")), |ui| collection_buttons(ui, app));
    ui.separator();
    for a in [Act::Parent, Act::ClearParent, Act::SelectParent, Act::SelectChildren, Act::SelectDescendants, Act::MakeSingleUser] {
        act_button(ui, app, a, true);
    }
}

/// Buttons moving the selection to the scene root, a collection or a new one.
fn collection_buttons(ui: &mut egui::Ui, app: &mut App) {
    let ids = app.selection.clone();
    if ui.button(format!("▣  {}", tr("Scene Collection"))).clicked() {
        app.move_to_collection(&ids, "");
        ui.close();
    }
    for (n, d) in collection_flat(&app.scene) {
        if ui.button(format!("{}🗀  {n}", "    ".repeat(d))).clicked() {
            app.move_to_collection(&ids, &n);
            ui.close();
        }
    }
    ui.separator();
    if ui.button(format!("➕  {}", tr("New Collection"))).clicked() {
        app.new_collection(None, Some(String::new()));
        let n = app.ui_state.active_col.clone();
        app.move_to_collection(&ids, &n);
        ui.close();
    }
}

/// Window listing collections: move the selection (M) or place an instance.
pub fn col_pick_window(app: &mut App, ctx: &egui::Context) {
    let Some(kind) = app.ui_state.col_pick else { return };
    let title = match kind {
        ColPick::Move => format!("🗀 {}", tr("Move to Collection")),
        ColPick::Instance => format!("📦 {}", tr("Collection Instance")),
    };
    let mut open = true;
    let mut done = false;
    let size = if app.prefs.touch { egui::vec2(280.0, 0.0) } else { egui::vec2(220.0, 0.0) };
    egui::Window::new(title).open(&mut open).resizable(false).collapsible(false).anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO).min_size(size).show(ctx, |ui| {
        let touch = app.prefs.touch;
        let big = egui::vec2(ui.available_width().max(size.x - 16.0), if touch { 36.0 } else { 24.0 });
        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
            if kind == ColPick::Move {
                let ids = app.selection.clone();
                if ui.add_sized(big, egui::Button::new(format!("▣  {}", tr("Scene Collection")))).clicked() {
                    app.move_to_collection(&ids, "");
                    done = true;
                }
            }
            for (n, d) in collection_flat(&app.scene) {
                if ui.add_sized(big, egui::Button::new(format!("{}🗀  {n}", "    ".repeat(d)))).clicked() {
                    match kind {
                        ColPick::Move => {
                            let ids = app.selection.clone();
                            app.move_to_collection(&ids, &n);
                        }
                        ColPick::Instance => app.add_collection_instance(&n),
                    }
                    done = true;
                }
            }
        });
        if kind == ColPick::Move {
            ui.separator();
            if ui.add_sized(big, egui::Button::new(format!("➕  {}", tr("New Collection")))).clicked() {
                let ids = app.selection.clone();
                app.new_collection(None, Some(String::new()));
                let n = app.ui_state.active_col.clone();
                app.move_to_collection(&ids, &n);
                done = true;
            }
        }
    });
    if done || !open || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        app.ui_state.col_pick = None;
    }
}

#[cfg(test)]
mod tests {
    use super::row_is_hidden;

    #[test]
    fn only_rows_near_the_visible_band_are_drawn() {
        let (h, clip_top, clip_bottom) = (22.0, 100.0, 400.0);
        let drawn = (0..3000).filter(|i| !row_is_hidden(*i as f32 * h, h, clip_top, clip_bottom)).count();
        // 300 px of view is about 14 rows, plus one row of margin on each side.
        assert!((14..=18).contains(&drawn), "{drawn} rows drawn");
        // The row just above and below stay drawn so scrolling shows no gap.
        assert!(!row_is_hidden(clip_top - h, h, clip_top, clip_bottom));
        assert!(!row_is_hidden(clip_bottom + 1.0, h, clip_top, clip_bottom));
        assert!(row_is_hidden(clip_top - 3.0 * h, h, clip_top, clip_bottom));
        assert!(row_is_hidden(clip_bottom + 2.0 * h, h, clip_top, clip_bottom));
    }
}
