//! Mobile interface (ported from the Unity version): a vertical icon rail on
//! the left, a floating bar on the top right, a mode pill on the top left, a
//! foldable timeline and sliding Outliner/Properties panels. The Blender parts
//! stay: the viewport navigation gizmo and gestures, F3 search, Shift+A, pie
//! menus and every keyboard shortcut. Automatic mode shares this composition
//! across window sizes; the legacy desktop override remains available.

use crate::actions::Act;
use crate::app::{App, EditSelMode, Mode, Tool};
use crate::panels;
use crate::theme::ACCENT;
use crate::tr;
use eframe::egui::{self, Align2, Color32, RichText};

/// Which interface the user wants.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug, serde::Serialize, serde::Deserialize)]
pub enum UiStyle {
    /// Shared adaptive composition on every platform.
    #[default]
    Auto,
    Mobile,
    Desktop,
}

impl UiStyle {
    pub const ALL: [UiStyle; 3] = [UiStyle::Auto, UiStyle::Mobile, UiStyle::Desktop];
    pub fn name(self) -> &'static str {
        match self {
            UiStyle::Auto => "Automatic",
            UiStyle::Mobile => "Mobile",
            UiStyle::Desktop => "Desktop",
        }
    }

}

/// True when this frame should draw the mobile layout.
pub fn active(app: &App, ctx: &egui::Context) -> bool {
    let on = app.prefs.ui_style != UiStyle::Desktop;
    if !on {
        ctx.data_mut(|d| d.remove::<f32>(egui::Id::unique("mobile_top_inset")));
    }
    on
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Objects,
    Properties,
}

#[derive(Clone, Copy, Default)]
struct State {
    side: Option<Side>,
    timeline: bool,
}

fn state_id() -> egui::Id {
    egui::Id::unique("atlas_mobile_state")
}

impl Side {
    fn from_u8(v: u8) -> Option<Side> {
        match v {
            1 => Some(Side::Objects),
            2 => Some(Side::Properties),
            _ => None,
        }
    }
    fn to_u8(s: Option<Side>) -> u8 {
        match s {
            None => 0,
            Some(Side::Objects) => 1,
            Some(Side::Properties) => 2,
        }
    }
}

fn load(ctx: &egui::Context) -> State {
    ctx.data(|d| d.get_temp::<(u8, bool)>(state_id())).map(|(s, t)| State { side: Side::from_u8(s), timeline: t }).unwrap_or_default()
}

fn store(ctx: &egui::Context, st: State) {
    ctx.data_mut(|d| d.insert_temp(state_id(), (Side::to_u8(st.side), st.timeline)));
}

fn panel_fill(ctx: &egui::Context) -> Color32 {
    ctx.global_style().visuals.panel_fill
}

/// Round icon-over-name button for the left rail.
fn rail_button(ui: &mut egui::Ui, w: f32, h: f32, icon: &str, label: &str, on: bool, enabled: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::click());
    let v = ui.style().visuals.clone();
    let fill = if on {
        ACCENT
    } else if resp.is_pointer_button_down_on() {
        v.widgets.active.weak_bg_fill
    } else {
        v.widgets.inactive.weak_bg_fill
    };
    let body = rect.shrink2(egui::vec2(3.0, 2.0));
    ui.painter().rect_filled(body, 8.0, fill);
    let fg = if !enabled {
        v.weak_text_color()
    } else if on {
        Color32::WHITE
    } else {
        v.text_color()
    };
    let icon_g = ui.painter().layout_no_wrap(icon.to_string(), egui::FontId::proportional(h * 0.38), fg);
    let name_g = ui.painter().layout_no_wrap(label.to_string(), egui::FontId::proportional(10.5), fg);
    let total = icon_g.size().y + name_g.size().y;
    let top = body.center().y - total * 0.5;
    ui.painter().galley(egui::pos2(body.center().x - icon_g.size().x * 0.5, top), icon_g.clone(), fg);
    let scale_ok = name_g.size().x <= body.width() - 2.0;
    let name_g = if scale_ok {
        name_g
    } else {
        ui.painter().layout(label.to_string(), egui::FontId::proportional(9.0), fg, f32::INFINITY)
    };
    ui.painter().galley(egui::pos2(body.center().x - name_g.size().x * 0.5, top + icon_g.size().y), name_g, fg);
    resp
}

fn act_rail(ui: &mut egui::Ui, app: &mut App, w: f32, h: f32, a: Act, label: &str, on: bool) {
    let en = a.enabled(app);
    if rail_button(ui, w, h, a.icon(), tr(label), on, en).clicked() && en {
        a.run(app, ui.ctx());
    }
}

/// The vertical bar of tools. Bone, edit and sculpt modes only show when the
/// active object supports them.
fn rail(app: &mut App, ui: &mut egui::Ui, w: f32) {
    let h = atlas_core::touch::metrics(ui.ctx().content_rect().height(), app.prefs.touch_button_size).rail_button;
    egui::ScrollArea::vertical().id_salt("mobile_rail").auto_shrink([false, false]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.add_space(2.0);
        act_rail(ui, app, w, h, Act::Home, "Home", false);
        for (tool, icon, name) in [(Tool::Select, "⬚", "Select"), (Tool::Move, "✥", "Move"), (Tool::Rotate, "⟳", "Rotate"), (Tool::Scale, "⇲", "Scale")] {
            if rail_button(ui, w, h, icon, tr(name), app.tool == tool && app.mode != Mode::Sculpt, true).clicked() {
                app.tool = tool;
            }
        }
        let has_arm = app.active_armature_id().is_some();
        let has_mesh = app.active_object().is_some_and(|o| o.mesh().is_some());
        if has_arm {
            act_rail(ui, app, w, h, Act::TogglePose, "Bone", app.mode == Mode::Pose);
        }
        if has_mesh || has_arm || app.mode == Mode::Edit {
            act_rail(ui, app, w, h, Act::ToggleEdit, "Edit", app.mode == Mode::Edit);
        }
        if has_mesh || app.mode == Mode::Sculpt {
            act_rail(ui, app, w, h, Act::ToggleSculpt, "Sculpt", app.mode == Mode::Sculpt);
        }
        if rail_button(ui, w, h, "🧲", tr("Snap"), app.snap, true).clicked() {
            app.toggle_snap();
        }
        let add = rail_button(ui, w, h, "➕", tr("Add"), app.place_on_tap, true);
        egui::Popup::menu(&add).show(|ui| {
            let before = app.scene.objects.len();
            panels::add_menu_items(ui, app);
            start_placing(app, before);
        });
        act_rail(ui, app, w, h, Act::Duplicate, "Duplicate", false);
        act_rail(ui, app, w, h, Act::Delete, "Delete", false);
        act_rail(ui, app, w, h, Act::SelectNone, "Deselect", false);
        if rail_button(ui, w, h, "☑", tr("Multi"), app.multi_select, true).clicked() {
            app.toggle_multi_select();
        }
        act_rail(ui, app, w, h, Act::FrameSelected, "Focus", false);
        ui.add_space(2.0);
    });
}

fn mode_badge(app: &App) -> (&'static str, Color32) {
    match app.mode {
        Mode::Object => ("OBJECT", ACCENT),
        Mode::Edit => ("EDIT", Color32::from_rgb(222, 140, 40)),
        Mode::Pose => ("POSE", Color32::from_rgb(60, 170, 200)),
        Mode::Sculpt => ("SCULPT", Color32::from_rgb(200, 90, 90)),
        Mode::Paint => ("PAINT", Color32::from_rgb(70, 170, 100)),
    }
}

fn mode_text(app: &App) -> String {
    let tool = if app.mode == Mode::Sculpt {
        tr("Sculpt").to_string()
    } else {
        tr(match app.tool {
            Tool::Select => "Select",
            Tool::Move => "Move",
            Tool::Rotate => "Rotate",
            Tool::Scale => "Scale",
        })
        .to_string()
    };
    let what = match app.selection.len() {
        0 => tr("Nothing selected").to_string(),
        1 => app.active_object().map(|o| o.name.clone()).unwrap_or_else(|| tr("Nothing selected").to_string()),
        n => format!("{n} {}", tr("selected")),
    };
    format!("{tool} · {what}")
}

/// After adding an object, switch to the simple placing flow: tap the ground
/// to put it there, drag it to slide it.
fn start_placing(app: &mut App, before: usize) {
    if app.scene.objects.len() > before && app.mode == Mode::Object {
        app.place_on_tap = true;
    }
}

/// Hint with a Done button while the placing flow is on.
fn place_hint(app: &mut App, ctx: &egui::Context, left: f32, top: f32, max_w: f32, b: f32) {
    let frame = egui::Frame::popup(&ctx.global_style()).fill(panel_fill(ctx).gamma_multiply(0.92)).corner_radius(20.0).inner_margin(egui::Margin::symmetric(8, 4));
    egui::Area::new(egui::Id::unique("mobile_place_hint")).fixed_pos(egui::pos2(left, top)).order(egui::Order::Foreground).show(ctx, |ui| {
        frame.show(ui, |ui| {
            ui.set_max_width(max_w);
            ui.horizontal(|ui| {
                ui.add(egui::Label::new(RichText::new(tr("Tap to place · drag the object to move it")).size(13.0)).truncate());
                if ui.add(egui::Button::new(RichText::new(format!("✔ {}", tr("Done"))).strong()).fill(ACCENT).min_size(egui::vec2(0.0, b))).clicked() {
                    app.place_on_tap = false;
                }
            });
        });
    });
}

fn floating_bar(app: &mut App, ctx: &egui::Context, left: f32, right: f32, top: f32, st: &mut State) -> egui::Rect {
    let b = atlas_core::touch::metrics(ctx.content_rect().height(), app.prefs.touch_button_size).bar_button;
    let avail = (right - left - 8.0 - atlas_core::touch::EDGE_SAFE).max(120.0);
    let frame = egui::Frame::popup(&ctx.global_style()).fill(panel_fill(ctx).gamma_multiply(0.94)).corner_radius(12.0).inner_margin(4.0);
    let resp = egui::Area::new(egui::Id::unique("mobile_float_bar"))
        .anchor(Align2::RIGHT_TOP, egui::vec2(right - ctx.content_rect().right() - atlas_core::touch::EDGE_SAFE, top))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            frame.show(ui, |ui| {
                ui.set_max_width(avail);
                ui.spacing_mut().interact_size.y = b;
                ui.spacing_mut().button_padding = egui::vec2(8.0, 4.0);
                ui.horizontal_wrapped(|ui| {
                    let sq = egui::vec2(b, b);
                    if ui.add_enabled(app.history.can_undo(), egui::Button::new(RichText::new("⟲").size(20.0)).min_size(sq)).clicked() {
                        app.undo();
                    }
                    if ui.add_enabled(app.history.can_redo(), egui::Button::new(RichText::new("⟳").size(20.0)).min_size(sq)).clicked() {
                        app.redo();
                    }
                    if ui.add(egui::Button::selectable(app.show_grid, RichText::new("▦").size(20.0)).min_size(sq)).clicked() {
                        app.show_grid = !app.show_grid;
                    }
                    if ui.add(egui::Button::selectable(app.camera_view, RichText::new("🎥").size(18.0)).min_size(sq)).clicked() {
                        Act::ViewCamera.run(app, ui.ctx());
                    }
                    let lbl = |icon: &str, name: &str| RichText::new(format!("{icon} {}", tr(name))).size(15.0);
                    if ui.add(egui::Button::selectable(st.timeline, lbl("▶", "Animate")).min_size(egui::vec2(0.0, b))).clicked() {
                        st.timeline = !st.timeline;
                    }
                    if ui.add(egui::Button::selectable(st.side == Some(Side::Properties), lbl("⚙", "Properties")).min_size(egui::vec2(0.0, b))).clicked() {
                        st.side = (st.side != Some(Side::Properties)).then_some(Side::Properties);
                    }
                    if ui.add(egui::Button::new(lbl("🎬", "Render")).min_size(egui::vec2(0.0, b))).clicked() {
                        Act::RenderImage.run(app, ui.ctx());
                    }
                    if ui.add(egui::Button::new(RichText::new("💾").size(18.0)).min_size(sq)).on_hover_text(tr("Save")).clicked() {
                        app.save(false);
                    }
                    ui.menu_button(RichText::new("☰").size(20.0), |ui| main_menu(app, ui, st)).response.on_hover_text(tr("Menu"));
                });
            });
        });
    resp.response.rect
}

fn main_menu(app: &mut App, ui: &mut egui::Ui, st: &mut State) {
    ui.set_min_width(230.0);
    egui::ScrollArea::vertical().max_height((ui.ctx().content_rect().height() - 120.0).max(160.0)).show(ui, |ui| {
        if ui.button(format!("☰  {}", tr("Scene Objects"))).clicked() {
            st.side = Some(Side::Objects);
            ui.close();
        }
        if ui.button(format!("🔎  {}", tr("Search Commands…"))).clicked() {
            Act::Search.run(app, ui.ctx());
            ui.close();
        }
        ui.separator();
        panels::menu_acts(ui, app, &[Act::Home, Act::New, Act::Open, Act::Save, Act::SaveAs, Act::Import, Act::Versions, Act::Library, Act::SaveToLibrary, Act::Downloads, Act::ExportBackup, Act::ImportBackup]);
        ui.separator();
        ui.menu_button(format!("👁  {}", tr("View")), |ui| {
            panels::menu_acts(ui, app, &[Act::ToggleStats, Act::ToggleFaceOrientation, Act::ToggleWireOnTop, Act::CycleMatcap, Act::ToolRuler, Act::ToolAnnotate, Act::ClearAnnotations]);
        });
        ui.menu_button(format!("🧭  {}", tr("Workspace")), |ui| {
            for ws in atlas_core::ux::Workspace::ALL {
                if ui.add(egui::Button::selectable(app.prefs.workspace == ws, format!("{} {}", ws.icon(), tr(ws.name())))).clicked() {
                    crate::ux::apply_workspace(app, ws);
                    ui.close();
                }
            }
        });
        ui.menu_button(format!("🧩  {}", tr("Scripting")), |ui| crate::ui_script::menu_items(ui, app));
        ui.menu_button(format!("✏  {}", tr("Modes")), |ui| {
            panels::menu_acts(ui, app, &[Act::ToggleEdit, Act::TogglePose, Act::ToggleSculpt, Act::TogglePaintTexture, Act::TogglePaintVertex]);
        });
        crate::ui_look::looks_button(app, ui);
        panels::menu_acts(ui, app, &[Act::PieMain, Act::Favorites]);
        ui.separator();
        panels::menu_acts(ui, app, &[Act::Preferences, Act::ToggleStats, Act::ReportBug]);
    });
}

fn mode_pill(app: &App, ctx: &egui::Context, left: f32, top: f32, max_w: f32) {
    let (badge, col) = mode_badge(app);
    let frame = egui::Frame::popup(&ctx.global_style()).fill(panel_fill(ctx).gamma_multiply(0.92)).corner_radius(20.0).inner_margin(egui::Margin::symmetric(6, 5));
    egui::Area::new(egui::Id::unique("mobile_mode_pill")).fixed_pos(egui::pos2(left, top)).order(egui::Order::Foreground).interactable(false).show(ctx, |ui| {
        frame.show(ui, |ui| {
            ui.set_max_width(max_w);
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!(" {} ", tr(badge))).strong().size(13.0).color(Color32::WHITE).background_color(col));
                ui.add(egui::Label::new(RichText::new(mode_text(app)).strong().size(15.0)).truncate());
            });
        });
    });
}

/// Outliner / Properties sliding over the viewport.
fn side_panel(app: &mut App, ctx: &egui::Context, view: egui::Rect, st: &mut State, top: f32, bottom: f32) {
    let Some(cur) = st.side else { return };
    // Smaller and movable: it floats over the view, drag it by its title bar
    // (or anywhere that is not a control) and close it with the ✕.
    let w = (view.width() * 0.34).clamp(240.0, 400.0).min(view.width() - 16.0);
    let h = ((bottom - top) * 0.82).clamp(120.0, 420.0).min((bottom - top).max(120.0));
    let frame = egui::Frame::popup(&ctx.global_style()).fill(panel_fill(ctx)).corner_radius(12.0).inner_margin(6.0);
    egui::Area::new(egui::Id::unique("mobile_side_panel")).default_pos(egui::pos2(view.right() - w - atlas_core::touch::EDGE_SAFE, top)).constrain_to(view).movable(true).order(egui::Order::Foreground).show(ctx, |ui| {
        frame.show(ui, |ui| {
            ui.set_width(w - 12.0);
            ui.set_height(h - 12.0);
            ui.horizontal(|ui| {
                let b = atlas_core::touch::metrics(ctx.content_rect().height(), app.prefs.touch_button_size).bar_button;
                ui.label(RichText::new("⠿").weak());
                for (side, name) in [(Side::Objects, "Scene Objects"), (Side::Properties, "Properties")] {
                    if ui.add(egui::Button::selectable(cur == side, tr(name)).min_size(egui::vec2(0.0, b))).clicked() {
                        st.side = Some(side);
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(egui::Button::new("✕").min_size(egui::vec2(b, b))).clicked() {
                        st.side = None;
                    }
                });
            });
            ui.separator();
            match cur {
                Side::Objects => {
                    ui.menu_button(format!("➕  {}", tr("Add")), |ui| {
                        let before = app.scene.objects.len();
                        panels::add_menu_items(ui, app);
                        start_placing(app, before);
                    });
                    egui::ScrollArea::vertical().id_salt("mobile_outliner").show(ui, |ui| panels::outliner(app, ui));
                }
                Side::Properties => panels::properties(app, ui),
            }
        });
    });
}

/// Fill the unsafe margins (notch, rounded corners) with the bar colour.
fn paint_safe_area(ctx: &egui::Context) {
    let full = ctx.input(|i| i.viewport_rect());
    let content = ctx.content_rect();
    if full == content {
        return;
    }
    let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Background, egui::Id::unique("mobile_safe_area")));
    let c = panel_fill(ctx);
    p.rect_filled(egui::Rect::from_min_max(full.min, egui::pos2(full.max.x, content.min.y)), 0.0, c);
    p.rect_filled(egui::Rect::from_min_max(egui::pos2(full.min.x, content.max.y), full.max), 0.0, c);
    p.rect_filled(egui::Rect::from_min_max(full.min, egui::pos2(content.min.x, full.max.y)), 0.0, c);
    p.rect_filled(egui::Rect::from_min_max(egui::pos2(content.max.x, full.min.y), full.max), 0.0, c);
}

pub fn layout(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let mut st = if ctx.data(|d| d.get_temp::<(u8, bool)>(state_id())).is_some() { load(&ctx) } else { State { side: Side::from_u8(app.prefs.adaptive_side), timeline: app.prefs.adaptive_timeline } };
    match app.ui_state.ux.panel_hint.take() {
        Some(crate::ux::PanelHint::Close) => st = State::default(),
        Some(crate::ux::PanelHint::Timeline) => st.timeline = true,
        Some(crate::ux::PanelHint::Properties) => st.side = Some(Side::Properties),
        None => {}
    }
    if app.clean_view {
        super::panels::clean_exit_button(app, &ctx);
        egui::CentralPanel::no_frame().show(ui, |ui| crate::viewport::show(app, ui));
        return;
    }
    let size = ctx.content_rect().size();
    let class = atlas_core::touch::LayoutClass::classify(size.x, size.y, app.prefs.touch || ctx.input(|i| i.any_touches()));
    let docked = class != atlas_core::touch::LayoutClass::Compact;
    paint_safe_area(&ctx);
    let rail_w = (atlas_core::touch::metrics(ctx.content_rect().height(), app.prefs.touch_button_size).rail_button + 22.0).clamp(58.0, 84.0);
    if app.prefs.show_toolbar {
        egui::Panel::left("mobile_rail_panel").resizable(false).exact_size(rail_w).show(ui, |ui| rail(app, ui, rail_w - 12.0));
    }

    if docked && app.prefs.show_sidebar {
        let panel = if app.prefs.panels_left { egui::Panel::left("adaptive_sidebar_left") } else { egui::Panel::right("adaptive_sidebar_right") };
        let response = panel.resizable(true).default_size(app.prefs.panel_width).size_range(240.0..=size.x * 0.4).show(ui, |ui| {
            ui.horizontal(|ui| {
                for (side, name) in [(Side::Objects, "Scene Objects"), (Side::Properties, "Properties")] {
                    if ui.selectable_label(st.side.unwrap_or(Side::Objects) == side, tr(name)).clicked() { st.side = Some(side); }
                }
            });
            ui.separator();
            if st.side == Some(Side::Properties) { panels::properties(app, ui); }
            else { egui::ScrollArea::vertical().show(ui, |ui| panels::outliner(app, ui)); }
        });
        app.prefs.panel_width = response.response.rect.width();
    }
    if st.timeline {
        let h = ctx.content_rect().height();
        let height = if app.graph.open || app.dope.open { (h * 0.55).clamp(160.0, 420.0) } else { (h * 0.36).clamp(96.0, 170.0) };
        egui::Panel::bottom(if app.graph.open { "mobile_graph" } else if app.dope.open { "mobile_dope" } else { "mobile_timeline" }).resizable(docked).default_size(if docked { app.prefs.timeline_height } else { height }).size_range(96.0..=h * 0.55).show(ui, |ui| {
            ui.spacing_mut().interact_size.y = app.prefs.touch_button_size.min(44.0);
            if docked { app.prefs.timeline_height = ui.max_rect().height(); }
            panels::timeline_contents(app, ui, true);
        });
    } else if app.mode != Mode::Object {
        // Brush / mesh / pose commands of the current mode.
        panels::touch_toolbar(app, ui);
    }

    let mut view = egui::Rect::NOTHING;
    egui::CentralPanel::no_frame().show(ui, |ui| {
        crate::viewport::show(app, ui);
        view = ui.max_rect();
    });

    // Floating widgets over the viewport.
    let narrow = view.width() < 760.0;
    let bar = floating_bar(app, &ctx, view.left(), view.right(), view.top() + 8.0, &mut st);
    let pill_top = if narrow || bar.left() < view.left() + 260.0 { bar.bottom() + 6.0 } else { view.top() + 8.0 };
    let pill_w = if narrow { view.width() - 16.0 } else { (bar.left() - view.left() - 20.0).max(160.0) };
    // On narrow screens an open panel takes the whole width: the pill makes room.
    let covered = narrow && st.side.is_some();
    if !covered {
        mode_pill(app, &ctx, view.left() + 8.0, pill_top, pill_w.min(420.0));
    }
    let mut hint_y = pill_top + 44.0;
    if !covered && app.place_on_tap && app.mode == Mode::Object && app.active().is_some() {
        let bb = atlas_core::touch::metrics(ctx.content_rect().height(), app.prefs.touch_button_size).bar_button;
        place_hint(app, &ctx, view.left() + 8.0, hint_y, (view.width() - 90.0).clamp(200.0, 380.0), bb.min(40.0));
        hint_y += 48.0;
    } else if app.mode != Mode::Object || app.active().is_none() {
        app.place_on_tap = false;
    }
    if !covered && app.mode == Mode::Edit && app.active_armature_id().is_none() {
        edit_select_modes(app, &ctx, view.left() + 8.0, hint_y);
    }
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique("mobile_top_inset"), (bar.bottom() - view.top()).max(0.0)));
    let side_top = bar.bottom() + 6.0;
    if !docked { side_panel(app, &ctx, view, &mut st, side_top, view.bottom() - 8.0); }
    app.prefs.adaptive_side = Side::to_u8(st.side);
    app.prefs.adaptive_timeline = st.timeline;
    store(&ctx, st);
}

/// Vertex / edge / face switch under the mode pill while editing a mesh.
fn edit_select_modes(app: &mut App, ctx: &egui::Context, left: f32, top: f32) {
    let b = atlas_core::touch::metrics(ctx.content_rect().height(), app.prefs.touch_button_size).bar_button;
    let frame = egui::Frame::popup(&ctx.global_style()).fill(panel_fill(ctx).gamma_multiply(0.92)).corner_radius(12.0).inner_margin(3.0);
    egui::Area::new(egui::Id::unique("mobile_edit_modes")).fixed_pos(egui::pos2(left, top)).order(egui::Order::Foreground).show(ctx, |ui| {
        frame.show(ui, |ui| {
            ui.horizontal(|ui| {
                for (m, icon, name) in [(EditSelMode::Vertex, "•", "Vertex"), (EditSelMode::Edge, "╱", "Edge"), (EditSelMode::Face, "◼", "Face")] {
                    if ui.add(egui::Button::selectable(app.sel_mode == m, format!("{icon} {}", tr(name))).min_size(egui::vec2(0.0, b))).clicked() {
                        app.set_edit_sel_mode(m);
                    }
                }
            });
        });
    });
}

/// "Interface style" selector for Preferences.
pub fn style_picker(app: &mut App, ui: &mut egui::Ui) {
    ui.checkbox(&mut app.prefs.panels_left, tr("Dock panels on the left"));
    ui.horizontal_wrapped(|ui| {
        for s in UiStyle::ALL {
            let b = if app.prefs.touch { app.prefs.touch_button_size } else { 0.0 };
            if ui.add(egui::Button::selectable(app.prefs.ui_style == s, tr(s.name())).min_size(egui::vec2(0.0, b))).clicked() {
                app.prefs.ui_style = s;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adaptive_preferences_migrate_and_round_trip() {
        let mut prefs: crate::app::Prefs = serde_json::from_str("{}").unwrap();
        assert_eq!(prefs.panel_width, 320.0);
        assert!(!prefs.adaptive_timeline);
        prefs.panel_width = 280.0;
        prefs.timeline_height = 145.0;
        prefs.panels_left = true;
        prefs.adaptive_side = 2;
        prefs.adaptive_timeline = true;
        let restored: crate::app::Prefs = serde_json::from_str(&serde_json::to_string(&prefs).unwrap()).unwrap();
        assert_eq!(restored.panel_width, 280.0);
        assert_eq!(restored.timeline_height, 145.0);
        assert!(restored.panels_left && restored.adaptive_timeline);
        assert_eq!(restored.adaptive_side, 2);
    }


    #[test]
    fn side_state_round_trips() {
        for s in [None, Some(Side::Objects), Some(Side::Properties)] {
            assert!(Side::from_u8(Side::to_u8(s)) == s);
        }
    }
}
