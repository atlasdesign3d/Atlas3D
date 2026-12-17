//! Scene panel: collections, objects, drag & drop, filter, context menus and
//! the collection picker window (M / collection instances).
//! 100% native vector icons, uniform 28px/44pt rows, Cool Slate-Lavender selection.

use crate::actions::Act;
use crate::app::{App, ColPick, Mode};
use crate::tr;
use crate::ui::icons::{self, Icon};
use crate::ui::primitives::{icon_button, secondary_button, well_text_edit};
use crate::ui::top_bar::act_menu_row;
use crate::ui::tokens::{self, radius, space, type_scale};
use atlas_core::scene::*;
use eframe::egui::{self, Align2, CornerRadius, FontId, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Vec2};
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
    let t = tokens::of(ui);
    if let Some(p) = r.dnd_hover_payload::<Drag>() {
        if can_drop(app, &p, &target) {
            ui.painter().rect_stroke(
                r.rect,
                CornerRadius::same(radius::CTRL),
                Stroke::new(1.5, t.accent),
                StrokeKind::Inside,
            );
        }
    }
    if let Some(p) = r.dnd_release_payload::<Drag>() {
        drop_on(app, &p, &target);
    }
}

/// Floating tag with vector icon that follows the pointer while dragging.
fn drag_ghost(app: &App, ui: &egui::Ui) {
    let Some(p) = egui::DragAndDrop::payload::<Drag>(ui.ctx()) else { return };
    let Some(pos) = ui.ctx().pointer_latest_pos() else { return };
    let t = tokens::of(ui);
    let info = match &*p {
        Drag::Obj(id) => app.scene.get(*id).map(|o| (Icon::for_obj_kind(&o.kind), o.name.clone())),
        Drag::Col(c) => Some((Icon::Folder, c.clone())),
    };
    let Some((icon, name)) = info else { return };
    let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("outliner_drag_ghost"));
    let painter = ui.ctx().layer_painter(layer);
    let font = FontId::proportional(type_scale::BODY);
    let galley = painter.layout_no_wrap(name, font, t.ink_primary);
    let pill = Rect::from_min_size(
        pos + Vec2::new(14.0, 10.0),
        Vec2::new(space::SM + 15.0 + 6.0 + galley.size().x + space::SM, 28.0),
    );
    painter.rect_filled(pill, CornerRadius::same(radius::CTRL), t.bg_elevated);
    painter.rect_stroke(pill, CornerRadius::same(radius::CTRL), Stroke::new(1.0, t.accent_edge), StrokeKind::Inside);
    let ic_rect = Rect::from_center_size(Pos2::new(pill.left() + space::SM + 7.5, pill.center().y), Vec2::splat(15.0));
    icons::paint(&painter, ic_rect, icon, t.accent);
    painter.galley(
        Pos2::new(ic_rect.right() + 6.0, pill.center().y - galley.size().y * 0.5),
        galley,
        t.ink_primary,
    );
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

/// Compact muted icon toggle inside an outliner row's right action columns.
fn row_toggle_icon(
    ui: &mut egui::Ui,
    icon: Icon,
    highlighted: bool,
    dimmed: bool,
    size: Vec2,
    tip: &str,
) -> bool {
    let t = tokens::of(ui);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(radius::CTRL), t.bg_hover);
    }
    let col = if highlighted {
        t.accent
    } else if resp.hovered() {
        t.ink_primary
    } else if dimmed {
        t.ink_muted.gamma_multiply(0.38)
    } else {
        t.ink_muted
    };
    let ic_rect = Rect::from_center_size(rect.center(), Vec2::splat(14.0));
    icons::paint(ui.painter(), ic_rect, icon, col);
    resp.on_hover_text(tip).clicked()
}

pub fn outliner(app: &mut App, ui: &mut egui::Ui) {
    let t = tokens::of(ui);
    let touch = app.prefs.touch || tokens::is_touch(ui);
    let row_h = if touch { space::ROW_TOUCH } else { space::ROW_DESKTOP };

    // Search filter + New Collection button.
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = space::XS;
        let (sr_rect, _) = ui.allocate_exact_size(Vec2::new(18.0, row_h), Sense::hover());
        let ic_r = Rect::from_center_size(sr_rect.center(), Vec2::splat(14.0));
        icons::paint(ui.painter(), ic_r, Icon::Search, t.ink_muted);

        let has_filter = !app.ui_state.outliner_filter.is_empty();
        let right_reserve = row_h + space::XS + if has_filter { row_h + space::XS } else { 0.0 };
        let w = (ui.available_width() - right_reserve).max(60.0);
        let filter_id = ui.make_persistent_id("outliner_filter_well");
        well_text_edit(
            ui,
            filter_id,
            &mut app.ui_state.outliner_filter,
            tr("Filter objects and collections"),
            w,
        );

        if has_filter
            && icon_button(ui, Some(Icon::Close), "", false, Vec2::splat(row_h))
                .on_hover_text(tr("Clear filter"))
                .clicked()
        {
            app.ui_state.outliner_filter.clear();
        }
        if icon_button(ui, Some(Icon::FolderPlus), "", false, Vec2::splat(row_h))
            .on_hover_text(tr("New Collection"))
            .clicked()
        {
            app.new_collection(None, None);
        }
    });
    ui.add_space(space::XS);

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

    // Virtualized row loop: only rows inside the visible clip band are drawn.
    let clip = ui.clip_rect();
    let virtualise = std::env::var_os("ATLAS_OUTLINER_FULL").is_none();
    let mut heights: [Option<f32>; 3] = [None; 3];
    let mut drawn = 0usize;
    ui.spacing_mut().item_spacing.y = 2.0;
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
            Row::Root => root_row(app, ui, row_h),
            Row::Col(name, depth) => collection_row(app, ui, &name, depth, row_h, touch),
            Row::Obj(id, depth) => object_row(app, ui, id, depth, &users, row_h, touch),
        }
        drawn += 1;
        if heights[kind].is_none() && virtualise {
            let h = ui.cursor().top() - top;
            if h > 1.0 {
                heights[kind] = Some(h);
            }
        }
    }
    LAST_DRAW.store(
        ((timer.elapsed().as_micros() as u64) << 24) | drawn.min(0xff_ffff) as u64,
        std::sync::atomic::Ordering::Relaxed,
    );
    drag_ghost(app, ui);
    if app.scene.objects.is_empty() && app.scene.collections.is_empty() {
        ui.add_space(space::SM);
        ui.label(RichText::new(tr("The scene is empty. Use Add to create an object.")).color(t.ink_muted));
    }
}

fn root_row(app: &mut App, ui: &mut egui::Ui, row_h: f32) {
    let t = tokens::of(ui);
    let active = app.ui_state.active_col.is_empty();
    let w = ui.available_width().max(120.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, row_h), Sense::click());
    let cr = CornerRadius::same(radius::CTRL);

    if active {
        ui.painter().rect_filled(rect, cr, t.accent_subtle);
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, cr, t.bg_hover);
    }

    let ic_rect = Rect::from_center_size(Pos2::new(rect.left() + space::SM + 7.5, rect.center().y), Vec2::splat(15.0));
    icons::paint(ui.painter(), ic_rect, Icon::Sheet, if active { t.accent } else { t.ink_secondary });
    ui.painter().text(
        Pos2::new(ic_rect.right() + space::SM, rect.center().y),
        Align2::LEFT_CENTER,
        tr("Scene Collection"),
        FontId::proportional(type_scale::BODY),
        if active { t.ink_primary } else { t.ink_secondary },
    );

    if resp.clicked() {
        app.ui_state.active_col.clear();
    }
    drop_zone(ui, app, &resp, Target::Root);
    resp.on_hover_text(tr("New objects go into the active collection - drop here to take things out of collections"));
}

fn collection_row(app: &mut App, ui: &mut egui::Ui, name: &str, depth: usize, row_h: f32, touch: bool) {
    let t = tokens::of(ui);
    let Some(col) = app.scene.collection(name).cloned() else { return };
    let collapsed = app.ui_state.col_collapsed.contains(name);
    let active = app.ui_state.active_col == name;
    let dim = col.excluded || !col.visible;
    let count = app.scene.objects.iter().filter(|o| o.collection == name).count();

    let avail_w = ui.available_width().max(120.0);
    let act_btn_w = if touch {
        if avail_w < 340.0 { 32.0 } else { space::ROW_TOUCH }
    } else {
        24.0
    };
    let act_sz = Vec2::new(act_btn_w, row_h);
    let actions_total = act_btn_w * 3.0 + 8.0;
    let chev_w = if touch { 28.0 } else { 20.0 };
    let grip_w = if touch { 24.0 } else { 0.0 };
    let max_indent = (avail_w - actions_total - chev_w - grip_w - 84.0).max(0.0);
    let indent = (depth as f32 * 14.0).min(max_indent);

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let full_w = ui.available_width().max(120.0);
        let row_rect = Rect::from_min_size(ui.cursor().min, Vec2::new(full_w, row_h));
        if active {
            ui.painter().rect_filled(row_rect, CornerRadius::same(radius::CTRL), t.accent_subtle);
        }

        if indent > 0.0 {
            ui.add_space(indent);
        }

        // Collapse / expand chevron.
        let (cr_rect, cr_resp) = ui.allocate_exact_size(Vec2::new(chev_w, row_h), Sense::click());
        if cr_resp.hovered() {
            ui.painter().rect_filled(cr_rect, CornerRadius::same(radius::CTRL), t.bg_hover);
        }
        let chev = if collapsed { Icon::ChevronRight } else { Icon::ChevronDown };
        icons::paint(
            ui.painter(),
            Rect::from_center_size(cr_rect.center(), Vec2::splat(13.0)),
            chev,
            if cr_resp.hovered() { t.ink_primary } else { t.ink_muted },
        );
        if cr_resp.on_hover_text(tr("Fold / unfold")).clicked() {
            if collapsed {
                app.ui_state.col_collapsed.remove(name);
            } else {
                app.ui_state.col_collapsed.insert(name.to_string());
            }
        }

        // Inline rename input.
        if let Some((old, buf)) = &mut app.ui_state.rename_col {
            if old == name {
                let ren_id = ui.make_persistent_id(("rename_col", name));
                let r = well_text_edit(ui, ren_id, buf, "", (ui.available_width() - space::XS).max(80.0));
                crate::ui::primitives::keep_focus(&r);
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
            let (gr, h) = ui.allocate_exact_size(Vec2::new(grip_w, row_h), Sense::drag());
            icons::paint(ui.painter(), Rect::from_center_size(gr.center(), Vec2::splat(14.0)), Icon::Grip, t.ink_muted);
            h.dnd_set_drag_payload(Drag::Col(name.to_string()));
            h.on_hover_text(tr("Drag to move"));
        }

        let main_w = (ui.available_width() - actions_total).max(52.0);
        let sense = if touch { Sense::click() } else { Sense::click_and_drag() };
        let (main_rect, r) = ui.allocate_exact_size(Vec2::new(main_w, row_h), sense);
        if r.hovered() && !active {
            ui.painter().rect_filled(main_rect, CornerRadius::same(radius::CTRL), t.bg_hover);
        }

        let ic_col = if active {
            t.accent
        } else if dim {
            t.ink_muted
        } else {
            t.ink_secondary
        };
        let txt_col = if active {
            t.ink_primary
        } else if dim {
            t.ink_muted
        } else {
            t.ink_secondary
        };
        let ic_rect = Rect::from_center_size(Pos2::new(main_rect.left() + 10.0, main_rect.center().y), Vec2::splat(15.0));
        icons::paint(ui.painter(), ic_rect, Icon::Folder, ic_col);

        let count_galley = if count > 0 {
            Some(ui.painter().layout_no_wrap(format!("{count}"), FontId::monospace(type_scale::META), t.ink_muted))
        } else {
            None
        };
        let count_reserve = count_galley.as_ref().map_or(0.0, |g| g.size().x + 8.0);
        let text_left = ic_rect.right() + 6.0;
        let text_clip = ui.painter().with_clip_rect(Rect::from_min_max(
            Pos2::new(text_left, main_rect.top()),
            Pos2::new((main_rect.right() - count_reserve).max(text_left), main_rect.bottom()),
        ));
        text_clip.text(
            Pos2::new(text_left, main_rect.center().y),
            Align2::LEFT_CENTER,
            name,
            FontId::proportional(type_scale::BODY),
            txt_col,
        );
        if let Some(g) = count_galley {
            ui.painter().galley(
                Pos2::new(main_rect.right() - g.size().x - 4.0, main_rect.center().y - g.size().y * 0.5),
                g,
                t.ink_muted,
            );
        }

        r.dnd_set_drag_payload(Drag::Col(name.to_string()));
        if r.clicked() {
            app.ui_state.active_col = name.to_string();
        }
        if r.double_clicked() {
            app.ui_state.rename_col = Some((name.to_string(), name.to_string()));
        }
        drop_zone(ui, app, &r, Target::Col(name.to_string()));
        r.context_menu(|ui| collection_menu(app, ui, name));
        if !crate::ui::shell::is_touch_ui(ui.ctx()) {
            r.on_hover_text(tr("Click to make active - double-click to rename - drag objects here"));
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let (mut inc, mut rend, mut vis) = (!col.excluded, col.render, col.visible);
            let a = row_toggle_icon(
                ui,
                if inc { Icon::CheckboxOn } else { Icon::CheckboxOff },
                false,
                !inc,
                act_sz,
                tr("Include in the scene (uncheck to exclude it)"),
            );
            let b = row_toggle_icon(ui, Icon::RenderCam, false, !rend, act_sz, tr("Show in renders"));
            let c = row_toggle_icon(
                ui,
                if vis { Icon::Eye } else { Icon::EyeOff },
                false,
                !vis,
                act_sz,
                tr("Show in viewport"),
            );
            if a {
                inc = !inc;
            }
            if b {
                rend = !rend;
            }
            if c {
                vis = !vis;
            }
            if a || b || c {
                if let Some(cm) = app.scene.collection_mut(name) {
                    cm.excluded = !inc;
                    cm.render = rend;
                    cm.visible = vis;
                }
                let s = &app.scene;
                let keep: Vec<ObjId> = app
                    .selection
                    .iter()
                    .copied()
                    .filter(|id| s.get(*id).is_some_and(|o| s.is_obj_visible(o)))
                    .collect();
                app.selection = keep;
                app.label("Collection Visibility");
            }
        });
    });
}

fn collection_menu(app: &mut App, ui: &mut egui::Ui, name: &str) {
    if ui.button(tr("Rename")).clicked() {
        app.ui_state.rename_col = Some((name.to_string(), name.to_string()));
        ui.close();
    }
    if ui.button(tr("New Collection")).clicked() {
        app.new_collection(None, Some(name.to_string()));
        ui.close();
    }
    if ui.button(tr("Add Instance")).clicked() {
        app.ui_state.active_col = name.to_string();
        app.add_collection_instance(name);
        ui.close();
    }
    if ui.button(tr("Select Objects")).clicked() {
        let tree = app.scene.collection_tree(name);
        let s = &app.scene;
        let ids: Vec<ObjId> = s
            .objects
            .iter()
            .filter(|o| tree.contains(&o.collection) && !o.locked && s.is_obj_visible(o))
            .map(|o| o.id)
            .collect();
        app.selection = ids;
        ui.close();
    }
    let can_move = !app.selection.is_empty() && app.mode == Mode::Object;
    if ui.add_enabled(can_move, egui::Button::new(tr("Move Selection Here"))).clicked() {
        let ids = app.selection.clone();
        app.move_to_collection(&ids, name);
        ui.close();
    }
    ui.separator();
    if ui
        .button(tr("Delete Collection"))
        .on_hover_text(tr("Its objects move to the parent collection"))
        .clicked()
    {
        app.delete_collection(name, false);
        ui.close();
    }
    if ui.button(tr("Delete Collection and Objects")).clicked() {
        app.delete_collection(name, true);
        ui.close();
    }
}

fn object_row(
    app: &mut App,
    ui: &mut egui::Ui,
    id: ObjId,
    depth: usize,
    users: &HashMap<usize, usize>,
    row_h: f32,
    touch: bool,
) {
    let t = tokens::of(ui);
    let Some(o) = app.scene.get(id) else { return };
    let (name, kind_icon, mut visible, mut render, mut locked) = (
        o.name.clone(),
        Icon::for_obj_kind(&o.kind),
        o.visible,
        o.render,
        o.locked,
    );
    let shared = o.mesh_ref().map_or(0, |m| users.get(&m.ptr()).copied().unwrap_or(0));
    let dim = !app.scene.is_obj_visible(o) || !visible;
    let is_cam = app.scene.active_camera == Some(id);
    let selected = app.selection.contains(&id);
    let active = app.active() == Some(id);

    let avail_w = ui.available_width().max(120.0);
    let act_btn_w = if touch {
        if avail_w < 340.0 { 32.0 } else { space::ROW_TOUCH }
    } else {
        24.0
    };
    let act_sz = Vec2::new(act_btn_w, row_h);
    let actions_total = act_btn_w * 3.0 + 8.0;
    let grip_w = if touch { 24.0 } else { 0.0 };
    let raw_indent = depth as f32 * 14.0 + if app.scene.collections.is_empty() { 4.0 } else { 16.0 };
    let max_indent = (avail_w - actions_total - grip_w - 84.0).max(0.0);
    let indent = raw_indent.min(max_indent);

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let full_w = ui.available_width().max(120.0);
        let row_rect = Rect::from_min_size(ui.cursor().min, Vec2::new(full_w, row_h));
        if selected || active {
            ui.painter().rect_filled(row_rect, CornerRadius::same(radius::CTRL), t.accent_subtle);
        }
        if active {
            let bar = Rect::from_min_max(
                Pos2::new(row_rect.left() + 1.0, row_rect.top() + 4.0),
                Pos2::new(row_rect.left() + 3.0, row_rect.bottom() - 4.0),
            );
            ui.painter().rect_filled(bar, CornerRadius::same(1), t.accent);
        }

        if indent > 0.0 {
            ui.add_space(indent);
        }

        if let Some((rid, buf)) = &mut app.ui_state.rename {
            if *rid == id {
                let ren_id = ui.make_persistent_id(("rename_obj", id));
                let r = well_text_edit(ui, ren_id, buf, "", (ui.available_width() - space::XS).max(80.0));
                crate::ui::primitives::keep_focus(&r);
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
            let (gr, h) = ui.allocate_exact_size(Vec2::new(grip_w, row_h), Sense::drag());
            icons::paint(ui.painter(), Rect::from_center_size(gr.center(), Vec2::splat(14.0)), Icon::Grip, t.ink_muted);
            h.dnd_set_drag_payload(Drag::Obj(id));
            h.on_hover_text(tr("Drag to move"));
        }

        let main_w = (ui.available_width() - actions_total).max(52.0);
        let sense = if touch { Sense::click() } else { Sense::click_and_drag() };
        let (main_rect, r) = ui.allocate_exact_size(Vec2::new(main_w, row_h), sense);
        if r.hovered() && !selected && !active {
            ui.painter().rect_filled(main_rect, CornerRadius::same(radius::CTRL), t.bg_hover);
        }

        // Vector ObjKind icon (accent when active/selected or active scene camera).
        let ic_col = if active || selected || is_cam {
            t.accent
        } else if dim {
            t.ink_muted.gamma_multiply(0.55)
        } else {
            t.ink_secondary
        };
        let txt_col = if active || selected {
            t.ink_primary
        } else if dim {
            t.ink_muted
        } else {
            t.ink_secondary
        };

        let ic_rect = Rect::from_center_size(Pos2::new(main_rect.left() + 10.0, main_rect.center().y), Vec2::splat(15.0));
        icons::paint(ui.painter(), ic_rect, kind_icon, ic_col);

        // Optional right meta badges inside main column: shared mesh count or active-camera indicator dot.
        let mut right_edge = main_rect.right() - 4.0;
        if is_cam {
            ui.painter().circle_filled(Pos2::new(right_edge - 3.0, main_rect.center().y), 3.0, t.accent);
            right_edge -= 10.0;
        }
        if shared > 1 {
            let g = ui.painter().layout_no_wrap(format!("x{shared}"), FontId::monospace(type_scale::META), t.ink_muted);
            let gw = g.size().x;
            ui.painter().galley(Pos2::new(right_edge - gw, main_rect.center().y - g.size().y * 0.5), g, t.ink_muted);
            right_edge -= gw + 6.0;
        }

        let text_left = ic_rect.right() + 6.0;
        let text_clip = ui.painter().with_clip_rect(Rect::from_min_max(
            Pos2::new(text_left, main_rect.top()),
            Pos2::new(right_edge.max(text_left), main_rect.bottom()),
        ));
        text_clip.text(
            Pos2::new(text_left, main_rect.center().y),
            Align2::LEFT_CENTER,
            &name,
            FontId::proportional(type_scale::BODY),
            txt_col,
        );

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
            if let Some(c) = app
                .scene
                .get(id)
                .map(|o| o.collection.clone())
                .filter(|c| app.scene.collection(c).is_some())
            {
                app.ui_state.active_col = c;
            }
        }
        if r.double_clicked() {
            app.ui_state.rename = Some((id, name.clone()));
        }
        if r.secondary_clicked() && !selected {
            app.select_only(id);
        }
        drop_zone(ui, app, &r, Target::Obj(id));
        r.context_menu(|ui| object_menu(app, ui, id));
        if !crate::ui::shell::is_touch_ui(ui.ctx()) {
            r.on_hover_text(tr("Click to select - Shift+click to add - double-click to rename - drag onto another object to parent, onto a collection to move"));
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let changed_l = row_toggle_icon(
                ui,
                if locked { Icon::Lock } else { Icon::Unlock },
                locked,
                !locked,
                act_sz,
                tr("Lock (cannot be selected or moved)"),
            );
            let changed_r = row_toggle_icon(ui, Icon::RenderCam, false, !render, act_sz, tr("Show in renders"));
            let changed_v = row_toggle_icon(
                ui,
                if visible { Icon::Eye } else { Icon::EyeOff },
                false,
                !visible,
                act_sz,
                tr("Show in viewport"),
            );
            if changed_l {
                locked = !locked;
            }
            if changed_r {
                render = !render;
            }
            if changed_v {
                visible = !visible;
            }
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
        act_menu_row(ui, app, a);
    }
    ui.separator();
    ui.menu_button(tr("Move to Collection"), |ui| collection_buttons(ui, app));
    ui.separator();
    for a in [
        Act::Parent,
        Act::ClearParent,
        Act::SelectParent,
        Act::SelectChildren,
        Act::SelectDescendants,
        Act::MakeSingleUser,
    ] {
        act_menu_row(ui, app, a);
    }
}

/// Buttons moving the selection to the scene root, a collection or a new one.
fn collection_buttons(ui: &mut egui::Ui, app: &mut App) {
    let ids = app.selection.clone();
    if ui.button(tr("Scene Collection")).clicked() {
        app.move_to_collection(&ids, "");
        ui.close();
    }
    for (n, d) in collection_flat(&app.scene) {
        if ui.button(format!("{}{n}", "  ".repeat(d))).clicked() {
            app.move_to_collection(&ids, &n);
            ui.close();
        }
    }
    ui.separator();
    if ui.button(format!("+ {}", tr("New Collection"))).clicked() {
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
        ColPick::Move => tr("Move to Collection"),
        ColPick::Instance => tr("Collection Instance"),
    };
    let mut open = true;
    let mut done = false;
    let touch = app.prefs.touch;
    let size = if touch { Vec2::new(280.0, 0.0) } else { Vec2::new(220.0, 0.0) };
    let win = egui::Window::new(title)
        .open(&mut open)
        .resizable(false)
        .collapsible(false)
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .min_size(size);
    crate::ui::shell::mobile_constrain_compact_dialog(ctx, win).show(ctx, |ui| {
            let row_h = if touch { space::ROW_TOUCH } else { space::ROW_DESKTOP };
            let big = Vec2::new(ui.available_width().max(size.x - 16.0), row_h);
            egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                if kind == ColPick::Move {
                    let ids = app.selection.clone();
                    if secondary_button(ui, Some(Icon::Sheet), tr("Scene Collection"), big).clicked() {
                        app.move_to_collection(&ids, "");
                        done = true;
                    }
                }
                for (n, d) in collection_flat(&app.scene) {
                    let lbl = format!("{}{n}", "  ".repeat(d));
                    if secondary_button(ui, Some(Icon::Folder), &lbl, big).clicked() {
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
                if secondary_button(ui, Some(Icon::FolderPlus), tr("New Collection"), big).clicked() {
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
        let drawn = (0..3000)
            .filter(|i| !row_is_hidden(*i as f32 * h, h, clip_top, clip_bottom))
            .count();
        // 300 px of view is about 14 rows, plus one row of margin on each side.
        assert!((14..=18).contains(&drawn), "{drawn} rows drawn");
        // The row just above and below stay drawn so scrolling shows no gap.
        assert!(!row_is_hidden(clip_top - h, h, clip_top, clip_bottom));
        assert!(!row_is_hidden(clip_bottom + 1.0, h, clip_top, clip_bottom));
        assert!(row_is_hidden(clip_top - 3.0 * h, h, clip_top, clip_bottom));
        assert!(row_is_hidden(clip_bottom + 2.0 * h, h, clip_top, clip_bottom));
    }
}
