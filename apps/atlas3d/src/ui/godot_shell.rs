//! Phone layout of the Godot ATLAS (kept in the Unity version too), on top
//! of everything the new ATLAS does:
//!
//! * a fixed tool rail on the left: Home · Select / Move / Rotate / Scale ·
//!   Pose / Edit / Sculpt (only when they apply) · Snap · Add / Duplicate /
//!   Delete / Deselect / Multi-select · Focus;
//! * a floating bar at the top right: Undo · Redo · Grid · Camera view ·
//!   Animate · Properties · Render · Save · Menu (search and every other
//!   command, as before);
//! * the mode pill at the top left: OBJECT / EDIT / POSE / SCULPT / PAINT and
//!   «tool · object». Tapping it opens the task modes.

use crate::actions::Act;
use crate::app::{App, Mode, Tool};
use crate::tr;
use crate::ui::icons::{self, Icon};
use crate::ui::mobile_deck::MobileSide;
use crate::ui::mobile_menu::{self, MenuKind};
use crate::ui::primitives::show_capsule;
use crate::ui::tokens::{self, radius, space};
use eframe::egui::{self, Align2, Color32, CornerRadius, Margin, Pos2, Rect, RichText, Sense, Stroke, Vec2};

/// Width of the left tool rail.
pub const RAIL_W: f32 = 64.0;

/// Godot purple used for the active tool, Render and checks.
const GODOT_PURPLE: Color32 = Color32::from_rgb(0x7B, 0x2F, 0xD6);
/// Dim purple square behind the active rail tool.
const GODOT_ACTIVE: Color32 = Color32::from_rgb(0x3C, 0x2A, 0x5C);
/// Blue «OBJECT» badge.
const GODOT_BLUE: Color32 = Color32::from_rgb(0x4A, 0x9E, 0xFF);

fn rail_button(ui: &mut egui::Ui, icon: Icon, hint: &str, active: bool) -> bool {
    let t = tokens::of(ui);
    let (r, resp) = ui.allocate_exact_size(Vec2::splat(space::ROW_TOUCH), Sense::click());
    let enabled = ui.is_enabled();
    let p = ui.painter();
    if active {
        p.rect_filled(r, CornerRadius::same(8), GODOT_ACTIVE);
    } else if enabled && (resp.hovered() || resp.is_pointer_button_down_on()) {
        p.rect_filled(r, CornerRadius::same(8), t.bg_hover);
    }
    let ink = if !enabled {
        t.ink_muted.gamma_multiply(0.6)
    } else if active {
        Color32::from_rgb(0xD9, 0xC4, 0xFF)
    } else {
        t.ink_primary
    };
    icons::paint(p, Rect::from_center_size(r.center(), Vec2::splat(20.0)), icon, ink);
    resp.on_hover_text(tr(hint)).clicked() && enabled
}

fn rail_sep(ui: &mut egui::Ui) {
    let t = tokens::of(ui);
    let (r, _) = ui.allocate_exact_size(Vec2::new(space::ROW_TOUCH, 9.0), Sense::hover());
    ui.painter().hline(r.x_range().shrink(6.0), r.center().y, Stroke::new(1.0, t.hairline));
}

/// The left tool rail. It reaches the screen edge (behind the notch too) and
/// scrolls when the phone is not tall enough. Returns its right edge.
pub fn show_rail(app: &mut App, ctx: &egui::Context, safe: Rect) -> f32 {
    let t = tokens::ctx(ctx);
    let content = ctx.content_rect();
    let right = safe.left() + RAIL_W;
    let panel = Rect::from_min_max(content.min, Pos2::new(right, content.bottom()));
    egui::Area::new(egui::Id::unique("godot_rail"))
        .fixed_pos(panel.min)
        .order(egui::Order::Middle)
        .show(ctx, |ui| {
            ui.painter().rect_filled(panel, CornerRadius::ZERO, if t.dark { Color32::from_rgb(0x16, 0x16, 0x1C) } else { t.bg_panel });
            ui.painter().vline(panel.right(), panel.y_range(), Stroke::new(1.0, t.hairline));
            // Swallow taps on the rail background so they never reach the view.
            ui.allocate_rect(panel, Sense::click_and_drag());
            let inner = Rect::from_min_max(
                Pos2::new(safe.left() + (RAIL_W - space::ROW_TOUCH) * 0.5, safe.top() + space::SM),
                Pos2::new(right, safe.bottom() - space::SM),
            );
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)));
            let out = egui::ScrollArea::vertical()
                .id_salt("godot_rail_scroll")
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(&mut child, |ui| {
                    ui.spacing_mut().item_spacing.y = space::XS;
                    rail_contents(app, ui);
                });
            // On a short (landscape) phone the rail does not fit: show that
            // there are more buttons further down (or up), they were hidden.
            let (view, top, full) = (out.inner_rect, out.state.clamped_offset().y, out.content_size.y);
            let fade = if t.dark { Color32::from_rgb(0x16, 0x16, 0x1C) } else { t.bg_panel };
            let hint = |dir_down: bool| {
                let y = if dir_down { view.bottom() - 9.0 } else { view.top() + 9.0 };
                let band = Rect::from_center_size(Pos2::new(panel.center().x, y), Vec2::new(RAIL_W - 2.0, 18.0));
                ui.painter().rect_filled(band, CornerRadius::ZERO, fade.gamma_multiply(0.92));
                let icon = if dir_down { Icon::ChevronDown } else { Icon::ChevronUp };
                icons::paint(ui.painter(), Rect::from_center_size(band.center(), Vec2::splat(16.0)), icon, GODOT_PURPLE.gamma_multiply(1.6));
            };
            if top + view.height() < full - 2.0 {
                hint(true);
            }
            if top > 2.0 {
                hint(false);
            }
        });
    right
}

fn rail_contents(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    if rail_button(ui, Icon::Home, "Home", false) {
        Act::Home.run(app, &ctx);
    }
    // «Add» first: on a landscape phone the end of the rail is off screen.
    let add_open = mobile_menu::is_open(&ctx, MenuKind::Add);
    if rail_button(ui, Icon::Plus, "Add", add_open || app.place_on_tap) {
        mobile_menu::toggle(&ctx, MenuKind::Add);
    }
    rail_sep(ui);
    for (tool, icon, act, hint) in [
        (Tool::Select, Icon::Select, Act::ToolSelect, "Select"),
        (Tool::Move, Icon::Move, Act::ToolMove, "Move"),
        (Tool::Rotate, Icon::Rotate, Act::ToolRotate, "Rotate"),
        (Tool::Scale, Icon::Scale, Act::ToolScale, "Scale"),
    ] {
        if rail_button(ui, icon, hint, app.tool == tool) {
            act.run(app, &ctx);
        }
    }
    // Only the modes the selection can enter, like the Godot rail.
    let has_rig = app.active_armature_id().is_some();
    let editable = app.active_object().is_some_and(|o| o.edit_len().is_some());
    let mesh = app.active_object().is_some_and(|o| o.mesh().is_some());
    if has_rig && rail_button(ui, Icon::Rig, "Pose", app.mode == Mode::Pose) {
        Act::TogglePose.run(app, &ctx);
    }
    if editable && rail_button(ui, Icon::Edit, "Edit", app.mode == Mode::Edit) {
        Act::ToggleEdit.run(app, &ctx);
    }
    if mesh && rail_button(ui, Icon::BrushDraw, "Sculpt", app.mode == Mode::Sculpt) {
        Act::ToggleSculpt.run(app, &ctx);
    }
    if rail_button(ui, Icon::Snap, "Snap", app.snap) {
        Act::ToggleSnap.run(app, &ctx);
    }
    rail_sep(ui);
    let any = !app.selection.is_empty();
    for (icon, act, hint) in [(Icon::Duplicate, Act::Duplicate, "Duplicate"), (Icon::Trash, Act::Delete, "Delete")] {
        if ui.add_enabled_ui(any, |ui| rail_button(ui, icon, hint, false)).inner {
            act.run(app, &ctx);
        }
    }
    if ui.add_enabled_ui(any, |ui| rail_button(ui, Icon::Close, "Deselect", false)).inner {
        Act::SelectNone.run(app, &ctx);
    }
    if rail_button(ui, Icon::MultiSelect, "Multi-Select", app.multi_select) {
        Act::ToggleMultiSelect.run(app, &ctx);
    }
    rail_sep(ui);
    if rail_button(ui, Icon::Focus, "Focus", false) {
        Act::FrameSelected.run(app, &ctx);
    }
}

/// Opens the main menu straight on its «Render» page.
fn open_render_menu(ctx: &egui::Context) {
    if mobile_menu::current(ctx).kind == Some(MenuKind::Main) {
        mobile_menu::close(ctx);
    } else {
        mobile_menu::open_page(ctx, MenuKind::Main, "Render");
    }
}

/// Gap between the screen top and the bar (the Godot bar sits right up there).
const BAR_TOP: f32 = 2.0;
/// Size of the bar icons.
const BAR_ICON: f32 = 21.0;
/// Width of an icon-only bar button (a little narrower than tall, as in Godot).
const BAR_BTN_W: f32 = 40.0;

/// A Godot bar button: a big outline icon and, when given, its label.
fn bar_button(ui: &mut egui::Ui, icon: Icon, label: &str, hint: &str, active: bool) -> bool {
    let t = tokens::of(ui);
    let font = egui::FontId::proportional(16.0);
    let galley = (!label.is_empty()).then(|| ui.fonts_mut(|f| f.layout_no_wrap(label.to_string(), font, t.ink_primary)));
    let w = galley.as_ref().map_or(BAR_BTN_W, |g| 10.0 + BAR_ICON + 7.0 + g.size().x + 10.0);
    let (r, resp) = ui.allocate_exact_size(Vec2::new(w, space::ROW_TOUCH), Sense::click());
    let enabled = ui.is_enabled();
    let p = ui.painter();
    if active || (enabled && (resp.hovered() || resp.is_pointer_button_down_on())) {
        let fill = if active && t.dark { GODOT_ACTIVE } else if t.dark { Color32::from_rgb(0x2C, 0x2F, 0x38) } else { t.bg_hover };
        p.rect_filled(r, CornerRadius::same(10), fill);
    }
    let ink = if enabled { t.ink_primary } else { t.ink_muted.gamma_multiply(0.6) };
    match galley {
        None => icons::paint(p, Rect::from_center_size(r.center(), Vec2::splat(BAR_ICON)), icon, ink),
        Some(g) => {
            let ic = Pos2::new(r.left() + 10.0 + BAR_ICON * 0.5, r.center().y);
            icons::paint(p, Rect::from_center_size(ic, Vec2::splat(BAR_ICON)), icon, ink);
            p.galley(Pos2::new(ic.x + BAR_ICON * 0.5 + 7.0, r.center().y - g.size().y * 0.5), g, ink);
        }
    }
    resp.on_hover_text(tr(hint)).clicked() && enabled
}

/// The floating bar at the top right. Returns its bottom edge.
pub fn show_top_bar(app: &mut App, ctx: &egui::Context, view: Rect, timeline_open: &mut bool, side: &mut Option<MobileSide>) -> f32 {
    let t = tokens::ctx(ctx);
    let content = ctx.content_rect();
    // «Render» keeps its name except on really narrow screens.
    let narrow = view.width() < 600.0;
    let resp = egui::Area::new(egui::Id::unique("godot_top_bar"))
        .anchor(Align2::RIGHT_TOP, Vec2::new(view.right() - content.right() - space::SM, crate::ui::shell::bar_top(ctx) - content.top() + BAR_TOP))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            show_capsule(ui, &t, 14, Margin::same(4), |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if ui.add_enabled_ui(app.history.can_undo(), |ui| bar_button(ui, Icon::Undo, "", "Undo", false)).inner {
                        app.undo();
                    }
                    if ui.add_enabled_ui(app.history.can_redo(), |ui| bar_button(ui, Icon::Redo, "", "Redo", false)).inner {
                        app.redo();
                    }
                    if bar_button(ui, if app.show_grid { Icon::Eye } else { Icon::EyeOff }, "", "Grid", false) {
                        app.show_grid = !app.show_grid;
                    }
                    // As in ATLAS 2.3: no camera button here (it is in ☰ → Viewport Camera).
                    if bar_button(ui, Icon::Timeline, "", "Animate", *timeline_open) {
                        *timeline_open = !*timeline_open;
                        if *timeline_open {
                            *side = None;
                        }
                    }
                    let props_on = *side == Some(MobileSide::Properties);
                    if bar_button(ui, Icon::Sliders, "", "Properties", props_on) {
                        *side = if props_on { None } else { Some(MobileSide::Properties) };
                    }
                    if render_button(ui, &t, narrow).clicked() {
                        open_render_menu(ctx);
                    }
                    if bar_button(ui, Icon::Save, "", "Save", false) {
                        Act::Save.run(app, ctx);
                    }
                    let menu_open = mobile_menu::is_open(ctx, MenuKind::Main);
                    if bar_button(ui, Icon::Menu, "", "Menu", menu_open) {
                        mobile_menu::toggle(ctx, MenuKind::Main);
                    }
                });
            });
        });
    resp.response.rect.bottom()
}

/// «Render» in the accent colour, as in the Godot bar.
fn render_button(ui: &mut egui::Ui, t: &tokens::Tokens, narrow: bool) -> egui::Response {
    let label = if narrow { String::new() } else { tr("Render").to_string() };
    let font = egui::FontId::proportional(16.0);
    let text_w = if label.is_empty() {
        0.0
    } else {
        ui.fonts_mut(|f| f.layout_no_wrap(label.clone(), font.clone(), t.cta_ink).size().x)
    };
    let w = if label.is_empty() { BAR_BTN_W } else { 10.0 + BAR_ICON + 7.0 + text_w + 12.0 };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, space::ROW_TOUCH), Sense::click());
    let fill = if resp.hovered() || resp.is_pointer_button_down_on() { GODOT_PURPLE.gamma_multiply(0.85) } else { GODOT_PURPLE };
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(10), fill);
    let ink = Color32::WHITE;
    let _ = t;
    if label.is_empty() {
        crate::ui::icons::paint(painter, Rect::from_center_size(rect.center(), Vec2::splat(BAR_ICON)), Icon::Render, ink);
    } else {
        let icon_c = Pos2::new(rect.left() + 10.0 + BAR_ICON * 0.5, rect.center().y);
        crate::ui::icons::paint(painter, Rect::from_center_size(icon_c, Vec2::splat(BAR_ICON)), Icon::Render, ink);
        painter.text(Pos2::new(icon_c.x + BAR_ICON * 0.5 + 7.0, rect.center().y), Align2::LEFT_CENTER, label, font, ink);
    }
    resp.on_hover_text(tr("Render"))
}

/// Badge + «tool · object» at the top left of the view. Tapping it opens
/// the task modes (Object, Edit, Sculpt, Paint, Pose, Animate, Look).
pub fn show_mode_pill(app: &mut App, ctx: &egui::Context, view: Rect, max_w: f32) -> f32 {
    let t = tokens::ctx(ctx);
    let (badge, color) = match app.mode {
        Mode::Object => ("OBJECT", GODOT_BLUE),
        Mode::Edit => ("EDIT", Color32::from_rgb(0xC9, 0x8A, 0x2E)),
        Mode::Sculpt => ("SCULPT", Color32::from_rgb(0xC9, 0x8A, 0x2E)),
        Mode::Paint => ("PAINT", Color32::from_rgb(0xC9, 0x8A, 0x2E)),
        Mode::Draw => ("DRAW", Color32::from_rgb(0xC9, 0x8A, 0x2E)),
        Mode::Pose => ("POSE", t.accent_edge),
    };
    let tool = match app.tool {
        _ if app.mode == Mode::Draw => tr(app.pencil.tool.label()),
        Tool::Select => tr("Select"),
        Tool::Move => tr("Move"),
        Tool::Rotate => tr("Rotate"),
        Tool::Scale => tr("Scale"),
    };
    let what = match app.active_object() {
        Some(o) => o.name.clone(),
        None => tr("Nothing selected").to_string(),
    };
    let info = if tool.is_empty() { what } else { format!("{tool} · {what}") };
    // Same row as the bar; when it sits under the bar, `view` starts below it.
    let top = if view.top() > crate::ui::shell::safe_rect(ctx).top() + 1.0 { view.top() } else { crate::ui::shell::bar_top(ctx) };
    let resp = egui::Area::new(egui::Id::unique("godot_mode_pill"))
        .fixed_pos(Pos2::new(view.left() + space::SM, top + BAR_TOP + 4.0))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            show_capsule(ui, &t, radius::CAPSULE, Margin { left: 4, right: 14, top: 4, bottom: 4 }, |ui| {
                ui.set_max_width((max_w - 20.0).max(110.0));
                ui.spacing_mut().interact_size.y = 26.0;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let font = egui::FontId::proportional(14.0);
                    let badge_ink = if app.mode == Mode::Object { Color32::from_rgb(0x0B, 0x1A, 0x33) } else { Color32::WHITE };
                    let galley = ui.fonts_mut(|f| f.layout_no_wrap(tr(badge).to_string(), font, badge_ink));
                    let size = Vec2::new(galley.size().x + 22.0, 26.0);
                    let (r, _) = ui.allocate_exact_size(size, Sense::hover());
                    ui.painter().rect_filled(r, CornerRadius::same(13), color);
                    ui.painter().galley(r.center() - galley.size() * 0.5, galley, badge_ink);
                    ui.add(egui::Label::new(RichText::new(info).size(15.0).color(t.ink_primary)).truncate().selectable(false));
                });
            });
            // Its own id: `interact` on the area response reused the area's
            // id with this frame's rect while the area registers last
            // frame's, which egui reports as «Double use of widget ID».
            ui.interact(ui.min_rect(), ui.scope_id().with("tap"), Sense::click())
        });
    if resp.inner.clicked() {
        mobile_menu::toggle(ctx, MenuKind::Mode);
    }
    resp.response.rect.bottom()
}

// ------------------------------------------------------------------ ☰ menu

/// What the left column of a Godot menu row shows.
#[derive(Clone, Copy, PartialEq)]
enum Mark {
    None,
    Check(bool),
    Radio(bool),
}

/// Centred section title between two hairlines («—— Vista ——»).
fn menu_section(ui: &mut egui::Ui, label: &str) {
    let t = tokens::of(ui);
    let w = ui.available_width();
    let (r, _) = ui.allocate_exact_size(Vec2::new(w, 26.0), Sense::hover());
    let font = egui::FontId::proportional(12.0);
    let g = ui.fonts_mut(|f| f.layout_no_wrap(tr(label).to_string(), font, t.ink_muted));
    let c = r.center();
    let half = g.size().x * 0.5 + 10.0;
    let stroke = Stroke::new(1.0, t.hairline);
    ui.painter().hline(r.left() + 6.0..=c.x - half, c.y, stroke);
    ui.painter().hline(c.x + half..=r.right() - 6.0, c.y, stroke);
    ui.painter().galley(c - g.size() * 0.5, g, t.ink_muted);
}

/// One row: [check/radio] icon label ……… shortcut.
fn menu_item(ui: &mut egui::Ui, mark: Mark, icon: Option<Icon>, label: &str, shortcut: &str, enabled: bool) -> egui::Response {
    let t = tokens::of(ui);
    let w = ui.available_width();
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 38.0), sense);
    let p = ui.painter();
    if enabled && (resp.hovered() || resp.is_pointer_button_down_on()) {
        p.rect_filled(r, CornerRadius::same(radius::CTRL), GODOT_ACTIVE);
    }
    let ink = if enabled { t.ink_primary } else { t.ink_muted };
    let mx = r.left() + 14.0;
    let cy = r.center().y;
    match mark {
        Mark::None => {}
        Mark::Check(on) => {
            let b = Rect::from_center_size(Pos2::new(mx, cy), Vec2::splat(12.0));
            if on {
                p.rect_filled(b, CornerRadius::same(3), GODOT_PURPLE);
                icons::paint(p, b.shrink(1.0), Icon::Check, Color32::WHITE);
            } else {
                p.rect_stroke(b, CornerRadius::same(3), Stroke::new(1.0, t.ink_muted), egui::StrokeKind::Inside);
            }
        }
        Mark::Radio(on) => {
            p.circle_stroke(Pos2::new(mx, cy), 6.0, Stroke::new(1.0, if on { t.accent } else { t.ink_muted }));
            if on {
                p.circle_filled(Pos2::new(mx, cy), 3.0, t.accent);
            }
        }
    }
    let ix = r.left() + 40.0;
    if let Some(ic) = icon {
        icons::paint(p, Rect::from_center_size(Pos2::new(ix, cy), Vec2::splat(16.0)), ic, ink);
    }
    let sc_w = if shortcut.is_empty() { 0.0 } else { ui.fonts_mut(|f| f.layout_no_wrap(shortcut.to_string(), egui::FontId::proportional(13.0), t.ink_muted).size().x) + 16.0 };
    let tx = ix + 18.0;
    let clip = p.with_clip_rect(Rect::from_min_max(Pos2::new(tx, r.top()), Pos2::new(r.right() - 8.0 - sc_w, r.bottom())));
    clip.text(Pos2::new(tx, cy), Align2::LEFT_CENTER, label, egui::FontId::proportional(15.0), ink);
    if !shortcut.is_empty() {
        p.text(Pos2::new(r.right() - 12.0, cy), Align2::RIGHT_CENTER, shortcut, egui::FontId::proportional(13.0), t.ink_muted);
    }
    resp
}

/// A command row; `mark` says whether it shows a check or radio for its state.
fn menu_act(ui: &mut egui::Ui, app: &mut App, act: Act, label: Option<&str>, mark: Mark) -> bool {
    let on = crate::ux::act_active(app, act);
    let mark = match mark {
        Mark::Check(_) => Mark::Check(on),
        Mark::Radio(_) => Mark::Radio(on),
        Mark::None => Mark::None,
    };
    let en = act.enabled(app);
    let label = label.map_or_else(|| tr(act.label()), tr);
    if menu_item(ui, mark, crate::ui::top_bar::icon_for_act(act), label, &act.shortcut_text(), en).clicked() && en {
        act.run(app, ui.ctx());
        return true;
    }
    false
}

/// The ☰ menu of the Godot ATLAS: one scrolling list with sections.
/// Every other command stays one tap away in «All Commands».
/// Returns true when the menu should close.
pub fn main_menu_list(
    app: &mut App,
    ui: &mut egui::Ui,
    subpage: &mut Option<&'static str>,
    side: &mut Option<MobileSide>,
    timeline_open: &mut bool,
) -> bool {
    ui.spacing_mut().item_spacing.y = 0.0;
    let mut close = false;
    menu_section(ui, "Project");
    if menu_item(ui, Mark::None, Some(Icon::Sheet), tr("Scene Objects"), "", true).clicked() {
        *side = Some(MobileSide::Objects);
        *timeline_open = false;
        close = true;
    }
    for a in [Act::Search, Act::Save, Act::Open, Act::Import, Act::Library] {
        close |= menu_act(ui, app, a, None, Mark::None);
    }
    menu_section(ui, "View");
    for (a, l) in [
        (Act::ViewFront, "Front"),
        (Act::ViewBack, "Rear"),
        (Act::ViewRight, "Right"),
        (Act::ViewLeft, "Left"),
        (Act::ViewTop, "Top"),
        (Act::ViewBottom, "Bottom"),
    ] {
        close |= menu_act(ui, app, a, Some(l), Mark::None);
    }
    menu_section(ui, "Viewport Camera");
    close |= menu_act(ui, app, Act::ToggleOrtho, Some("Orthographic"), Mark::Check(false));
    close |= menu_act(ui, app, Act::FrameSelected, None, Mark::None);
    close |= menu_act(ui, app, Act::FrameAll, None, Mark::None);
    close |= menu_act(ui, app, Act::ViewCamera, Some("Camera View"), Mark::Check(false));
    if menu_item(ui, Mark::Check(app.show_grid), Some(Icon::Grid), tr("Grid"), "", true).clicked() {
        app.show_grid = !app.show_grid;
    }
    menu_section(ui, "Viewport (does not change the render)");
    close |= menu_act(ui, app, Act::ToggleXray, None, Mark::Check(false));
    close |= menu_act(ui, app, Act::ToggleWireOnTop, None, Mark::Check(false));
    close |= menu_act(ui, app, Act::ToggleFaceOrientation, None, Mark::Check(false));
    menu_section(ui, "Shading");
    for (a, l) in [(Act::ShadingWire, "Wireframe"), (Act::ShadingSolid, "Solid"), (Act::ShadingMaterial, "Material")] {
        close |= menu_act(ui, app, a, Some(l), Mark::Radio(false));
    }
    menu_section(ui, "Create");
    if menu_item(ui, Mark::None, Some(Icon::Camera), tr("Render Image or Video…"), "", true).clicked() {
        *subpage = Some("Render");
    }
    if menu_item(ui, Mark::None, Some(Icon::Save), tr("Export 3D Model…"), "", true).clicked() {
        *subpage = Some("Export");
    }
    menu_section(ui, "Application");
    close |= menu_act(ui, app, Act::Preferences, None, Mark::None);
    close |= menu_act(ui, app, Act::ToggleToaster, None, Mark::Check(false));
    if menu_item(ui, Mark::Check(app.prefs.show_stats), Some(Icon::Sliders), tr("Performance Monitor"), "", true).clicked() {
        Act::ToggleStats.run(app, ui.ctx());
    }
    close |= menu_act(ui, app, Act::Help, Some("Getting Started Guide"), Mark::None);
    close |= menu_act(ui, app, Act::About, None, Mark::None);
    if menu_item(ui, Mark::None, Some(Icon::More), tr("All Commands"), "", true).clicked() {
        *subpage = Some("All Commands");
    }
    crate::ui::primitives::hairline_sep(ui);
    close |= menu_act(ui, app, Act::Home, Some("Close Project"), Mark::None);
    close
}
