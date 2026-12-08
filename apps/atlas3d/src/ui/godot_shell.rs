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
use crate::ui::icons::Icon;
use crate::ui::mobile_deck::MobileSide;
use crate::ui::mobile_menu::{self, MenuKind};
use crate::ui::primitives::{icon_button_r, show_capsule};
use crate::ui::tokens::{self, radius, space};
use eframe::egui::{self, Align2, Color32, CornerRadius, Margin, Pos2, Rect, RichText, Sense, Stroke, Vec2};

/// Width of the left tool rail.
pub const RAIL_W: f32 = 64.0;

fn rail_button(ui: &mut egui::Ui, icon: Icon, hint: &str, active: bool) -> bool {
    icon_button_r(ui, Some(icon), "", active, Vec2::splat(space::ROW_TOUCH), radius::CAPSULE_IN)
        .on_hover_text(tr(hint))
        .clicked()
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
            ui.painter().rect_filled(panel, CornerRadius::ZERO, t.bg_panel);
            ui.painter().vline(panel.right(), panel.y_range(), Stroke::new(1.0, t.hairline));
            // Swallow taps on the rail background so they never reach the view.
            ui.allocate_rect(panel, Sense::click_and_drag());
            let inner = Rect::from_min_max(
                Pos2::new(safe.left() + (RAIL_W - space::ROW_TOUCH) * 0.5, safe.top() + space::SM),
                Pos2::new(right, safe.bottom() - space::SM),
            );
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)));
            egui::ScrollArea::vertical()
                .id_salt("godot_rail_scroll")
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(&mut child, |ui| {
                    ui.spacing_mut().item_spacing.y = space::XS;
                    rail_contents(app, ui);
                });
        });
    right
}

fn rail_contents(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    if rail_button(ui, Icon::Home, "Home", false) {
        Act::Home.run(app, &ctx);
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
    let add_open = mobile_menu::is_open(&ctx, MenuKind::Add);
    if rail_button(ui, Icon::Plus, "Add", add_open || app.place_on_tap) {
        mobile_menu::toggle(&ctx, MenuKind::Add);
    }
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

/// The floating bar at the top right. Returns its bottom edge.
pub fn show_top_bar(app: &mut App, ctx: &egui::Context, view: Rect, timeline_open: &mut bool, side: &mut Option<MobileSide>) -> f32 {
    let t = tokens::ctx(ctx);
    let content = ctx.content_rect();
    let sq = Vec2::splat(space::ROW_TOUCH);
    let r = radius::CAPSULE_IN;
    let narrow = view.width() < 640.0;
    let resp = egui::Area::new(egui::Id::unique("godot_top_bar"))
        .anchor(Align2::RIGHT_TOP, Vec2::new(view.right() - content.right() - space::SM, view.top() - content.top() + space::SM))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            show_capsule(ui, &t, radius::CAPSULE, Margin::same(4), |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    let undo = ui.add_enabled_ui(app.history.can_undo(), |ui| icon_button_r(ui, Some(Icon::Undo), "", false, sq, r));
                    if undo.inner.on_hover_text(tr("Undo")).clicked() {
                        app.undo();
                    }
                    let redo = ui.add_enabled_ui(app.history.can_redo(), |ui| icon_button_r(ui, Some(Icon::Redo), "", false, sq, r));
                    if redo.inner.on_hover_text(tr("Redo")).clicked() {
                        app.redo();
                    }
                    if icon_button_r(ui, Some(if app.show_grid { Icon::Eye } else { Icon::EyeOff }), "", false, sq, r)
                        .on_hover_text(tr("Grid"))
                        .clicked()
                    {
                        app.show_grid = !app.show_grid;
                    }
                    if icon_button_r(ui, Some(Icon::Camera), "", app.camera_view, sq, r).on_hover_text(tr("Camera View")).clicked() {
                        Act::ViewCamera.run(app, ctx);
                    }
                    let anim_label = if narrow { "" } else { tr("Animate") };
                    if icon_button_r(ui, Some(Icon::Timeline), anim_label, *timeline_open, Vec2::new(space::ROW_TOUCH, space::ROW_TOUCH), r)
                        .on_hover_text(tr("Animate"))
                        .clicked()
                    {
                        *timeline_open = !*timeline_open;
                        if *timeline_open {
                            *side = None;
                        }
                    }
                    let props_on = *side == Some(MobileSide::Properties);
                    if icon_button_r(ui, Some(Icon::Settings), "", props_on, sq, r).on_hover_text(tr("Properties")).clicked() {
                        *side = if props_on { None } else { Some(MobileSide::Properties) };
                    }
                    if render_button(ui, &t, narrow).clicked() {
                        open_render_menu(ctx);
                    }
                    if icon_button_r(ui, Some(Icon::Save), "", false, sq, r).on_hover_text(tr("Save")).clicked() {
                        Act::Save.run(app, ctx);
                    }
                    let menu_open = mobile_menu::is_open(ctx, MenuKind::Main);
                    if icon_button_r(ui, Some(Icon::Menu), "", menu_open, sq, r).on_hover_text(tr("Menu")).clicked() {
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
    let font = egui::FontId::proportional(14.0);
    let text_w = if label.is_empty() {
        0.0
    } else {
        ui.fonts_mut(|f| f.layout_no_wrap(label.clone(), font.clone(), t.cta_ink).size().x)
    };
    let w = if label.is_empty() { space::ROW_TOUCH } else { 16.0 + 6.0 + text_w + 24.0 };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, space::ROW_TOUCH), Sense::click());
    let fill = if resp.hovered() || resp.is_pointer_button_down_on() { t.accent_edge } else { t.accent };
    let painter = ui.painter();
    painter.rect_filled(rect.shrink(3.0), CornerRadius::same(radius::CAPSULE_IN), fill);
    let ink = Color32::from_rgb(0x14, 0x10, 0x24);
    if label.is_empty() {
        crate::ui::icons::paint(painter, Rect::from_center_size(rect.center(), Vec2::splat(16.0)), Icon::Render, ink);
    } else {
        let icon_c = Pos2::new(rect.left() + 12.0 + 8.0, rect.center().y);
        crate::ui::icons::paint(painter, Rect::from_center_size(icon_c, Vec2::splat(16.0)), Icon::Render, ink);
        painter.text(Pos2::new(icon_c.x + 8.0 + 6.0, rect.center().y), Align2::LEFT_CENTER, label, font, ink);
    }
    resp.on_hover_text(tr("Render"))
}

/// Badge + «tool · object» at the top left of the view. Tapping it opens
/// the task modes (Object, Edit, Sculpt, Paint, Pose, Animate, Look).
pub fn show_mode_pill(app: &mut App, ctx: &egui::Context, view: Rect, max_w: f32) -> f32 {
    let t = tokens::ctx(ctx);
    let (badge, color) = match app.mode {
        Mode::Object => ("OBJECT", t.bg_active),
        Mode::Edit => ("EDIT", Color32::from_rgb(0xC9, 0x8A, 0x2E)),
        Mode::Sculpt => ("SCULPT", Color32::from_rgb(0xC9, 0x8A, 0x2E)),
        Mode::Paint => ("PAINT", Color32::from_rgb(0xC9, 0x8A, 0x2E)),
        Mode::Pose => ("POSE", t.accent_edge),
    };
    let tool = match app.tool {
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
    let resp = egui::Area::new(egui::Id::unique("godot_mode_pill"))
        .fixed_pos(Pos2::new(view.left() + space::SM, view.top() + space::SM))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            show_capsule(ui, &t, radius::CAPSULE, Margin::symmetric(6, 6), |ui| {
                ui.set_max_width(max_w.max(160.0));
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = space::SM;
                    let font = egui::FontId::proportional(12.0);
                    let galley = ui.fonts_mut(|f| f.layout_no_wrap(tr(badge).to_string(), font, Color32::WHITE));
                    let size = Vec2::new(galley.size().x + 20.0, 30.0);
                    let (r, _) = ui.allocate_exact_size(size, Sense::hover());
                    ui.painter().rect_filled(r, CornerRadius::same(radius::CAPSULE_IN), color);
                    ui.painter().galley(r.center() - galley.size() * 0.5, galley, Color32::WHITE);
                    ui.add(egui::Label::new(RichText::new(info).size(15.0).strong().color(t.ink_primary)).truncate().selectable(false));
                });
            });
        });
    let r = resp.response.interact(Sense::click());
    if r.clicked() {
        mobile_menu::toggle(ctx, MenuKind::Mode);
    }
    resp.response.rect.bottom()
}
