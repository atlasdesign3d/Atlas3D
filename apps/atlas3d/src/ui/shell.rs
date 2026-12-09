//! Unified adaptive layout orchestrator across:
//! - `DesktopWide` (>= 1240pt, split Outliner + Inspector)
//! - `DesktopRegular` (1000-1239pt, 2-segment Scene/Inspector)
//! - `MobilePortrait` (Compact portrait, window-free, zero left rail, Deep Sheet)
//! - `MobileLandscape` (Compact landscape, window-free, zero left rail, 320pt right drawer)

use crate::app::{App, Mode, Tool};
use crate::panels;
use crate::tr;
use crate::ui::icons::{self, Icon};
use crate::ui::mobile_deck::{self, MobileSide, MobileTask};
use crate::ui::mobile_menu;
use crate::ui::primitives::{
    hairline_sep, icon_button, paint_top_edge_line, popup_frame, segmented_bar_full,
};
use crate::ui::scrub::elastic_touch_rail_with_height;
use crate::ui::tokens::{self, radius, space, type_scale};
use crate::ui::{mode_strip, status_bar, timeline, tool_rail, top_bar};
use atlas_core::modifiers::ModKind;
use atlas_core::touch::LayoutClass;
use eframe::egui::{self, Align2, Margin, Pos2, Rect, RichText, Stroke, Vec2};

/// Logical-point safe-area insets clearing system bars, cutouts, and gesture pills.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SafeInsets {
    pub top: f32,
    pub bottom: f32,
    pub left: f32,
    pub right: f32,
}

/// True whenever the active interface is Mobile (`MobilePortrait` / `MobileLandscape`)
/// or running on Android, so touch menus, safe insets, and PC-shortcut suppression engage.
pub fn is_touch_ui(ctx: &egui::Context) -> bool {
    if cfg!(target_os = "android") {
        return true;
    }
    ctx.data(|d| d.get_temp::<bool>(egui::Id::unique("atlas_is_mobile")))
        .unwrap_or(false)
}

/// Platform safe-area insets in logical egui points.
pub fn safe_insets(ctx: &egui::Context) -> SafeInsets {
    if !is_touch_ui(ctx) {
        return SafeInsets::default();
    }
    #[cfg(target_os = "android")]
    {
        let content = ctx.content_rect();
        let ppp = ctx.pixels_per_point().max(1.0);
        let px = crate::android::safe_insets_px();
        // Safety floors clear notches, status bars, and gesture pills even before
        // the first native inset callback completes.
        let top = (px[0] / ppp).max(28.0).min(content.height() * 0.25);
        let bottom = (px[1] / ppp).max(18.0).min(content.height() * 0.25);
        let left = (px[2] / ppp).max(8.0).min(content.width() * 0.20);
        let right = (px[3] / ppp).max(8.0).min(content.width() * 0.20);
        SafeInsets { top, bottom, left, right }
    }
    #[cfg(not(target_os = "android"))]
    {
        SafeInsets {
            top: 10.0,
            bottom: 10.0,
            left: 10.0,
            right: 10.0,
        }
    }
}

/// Top edge for the floating top bar and mode pill: only the real status
/// bar / notch inset, without the 28pt safety floor of [`safe_insets`].
pub fn bar_top(ctx: &egui::Context) -> f32 {
    let content = ctx.content_rect();
    #[cfg(target_os = "android")]
    {
        let ppp = ctx.pixels_per_point().max(1.0);
        let px = crate::android::safe_insets_px();
        content.top() + (px[0] / ppp).min(content.height() * 0.25)
    }
    #[cfg(not(target_os = "android"))]
    {
        content.top() + safe_insets(ctx).top.min(4.0)
    }
}

/// Viewport rectangle inset by [`safe_insets`], guaranteed non-degenerate.
pub fn safe_rect(ctx: &egui::Context) -> Rect {
    let content = ctx.content_rect();
    let ins = safe_insets(ctx);
    let min = Pos2::new(
        (content.left() + ins.left).min(content.right() - 60.0),
        (content.top() + ins.top).min(content.bottom() - 60.0),
    );
    let max = Pos2::new(
        (content.right() - ins.right).max(min.x + 60.0),
        (content.bottom() - ins.bottom).max(min.y + 60.0),
    );
    Rect::from_min_max(min, max)
}

/// The part of the screen the editor's own buttons leave free: right of the
/// tool rail and under the top bar (the whole safe area on the start screen).
/// Full-size windows go here so the rail and the bar never cover them.
pub fn editor_free_rect(ctx: &egui::Context) -> Rect {
    let sr = safe_rect(ctx);
    let top = ctx.data(|d| d.get_temp::<f32>(egui::Id::unique("mobile_top_inset"))).unwrap_or(0.0);
    if top <= 0.0 {
        return sr;
    }
    let content = ctx.content_rect();
    let left = (sr.left() + crate::ui::godot_shell::RAIL_W).min(sr.right() - 160.0);
    let top = (content.top() + top).max(sr.top()).min(sr.bottom() - 160.0);
    Rect::from_min_max(Pos2::new(left, top), sr.max)
}

/// Pin a secondary `egui::Window` cleanly inside `safe_rect` on Mobile so dialogs
/// never overflow phone edges; leaves Desktop windows untouched.
pub fn mobile_constrain_window<'a>(
    ctx: &egui::Context,
    win: egui::Window<'a>,
) -> egui::Window<'a> {
    if !is_touch_ui(ctx) {
        return win;
    }
    let sr = editor_free_rect(ctx).shrink(8.0);
    let w = sr.width().max(160.0);
    let h = sr.height().max(160.0);
    // Above the floating buttons of the editor (Scene, bottom deck…).
    win.constrain_to(sr)
        .order(egui::Order::Foreground)
        .movable(false)
        .collapsible(false)
        .resizable(false)
        .min_size([120.0, 120.0])
        .max_size([w, h])
        .fixed_pos(sr.min)
        .fixed_size([w, h])
}

/// Pin a compact secondary dialog (e.g. Delete/Dissolve, Rename Marker, About)
/// centered inside `safe_rect` on Mobile; leaves Desktop dialogs untouched.
pub fn mobile_constrain_compact_dialog<'a>(
    ctx: &egui::Context,
    win: egui::Window<'a>,
) -> egui::Window<'a> {
    if !is_touch_ui(ctx) {
        return win;
    }
    let sr = editor_free_rect(ctx).shrink(12.0);
    let max_w = sr.width().clamp(180.0, 360.0);
    let max_h = (sr.height() * 0.78).max(140.0);
    win.constrain_to(sr)
        .order(egui::Order::Foreground)
        .movable(false)
        .collapsible(false)
        .resizable(false)
        .vscroll(true)
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .min_width(160.0)
        .default_width(max_w)
        .max_width(max_w)
        .max_height(max_h)
}

/// Which interface style the user prefers.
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

/// "Interface style" selector for Preferences.
pub fn style_picker(app: &mut App, ui: &mut egui::Ui) {
    ui.checkbox(&mut app.prefs.panels_left, tr("Dock panels on the left"));
    ui.horizontal_wrapped(|ui| {
        for s in UiStyle::ALL {
            let b = if app.prefs.touch {
                app.prefs.touch_button_size
            } else {
                0.0
            };
            if ui
                .add(
                    egui::Button::selectable(app.prefs.ui_style == s, tr(s.name()))
                        .min_size(Vec2::new(0.0, b)),
                )
                .clicked()
            {
                app.prefs.ui_style = s;
            }
        }
    });
}

/// Shared contents for docked Desktop sidebar (Wide split / Regular 2-segment)
/// and Landscape mobile right overlay drawer.
/// Returns the selected tab (`1` = Scene Objects, `2` = Properties), or `0` after closing.
pub(crate) fn inspector(
    app: &mut App,
    ui: &mut egui::Ui,
    selected: u8,
    closable: bool,
    wide: bool,
) -> u8 {
    let size = ui.ctx().content_rect().size();
    let t = tokens::of(ui);

    if wide {
        let outliner_resp = egui::Panel::top("adaptive_objects")
            .resizable(true)
            .default_size((size.y * 0.34).clamp(242.0, 300.0))
            .size_range(96.0..=(size.y * 0.6).max(160.0))
            .frame(egui::Frame::NONE.fill(t.bg_panel))
            .show(ui, |ui| {
                ui.add_space(space::XS);
                ui.horizontal(|ui| {
                    let (ic_r, _) =
                        ui.allocate_exact_size(Vec2::splat(15.0), egui::Sense::hover());
                    icons::paint(ui.painter(), ic_r, Icon::Sheet, t.accent);
                    ui.label(
                        RichText::new(tr("Scene Objects"))
                            .font(tokens::font_semibold(type_scale::TITLE))
                            .color(t.ink_primary),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let add = icon_button(ui, Some(Icon::Plus), "", false, Vec2::splat(28.0))
                            .on_hover_text(tr("Add an object"));
                        egui::Popup::menu(&add).show(|ui| panels::add_menu_items(ui, app));
                    });
                });
                hairline_sep(ui);
                let scroll_h = ui.available_height().max(64.0);
                egui::ScrollArea::vertical()
                    .id_salt("adaptive_objects_scroll")
                    .min_scrolled_height(scroll_h)
                    .auto_shrink([false, false])
                    .show(ui, |ui| panels::outliner(app, ui));
            });
        // Crisp 1px bottom hairline divider so scrolled Outliner rows clip cleanly above Inspector tabs.
        let r = outliner_resp.response.rect;
        let y = r.bottom() - 0.5;
        ui.painter().line_segment(
            [Pos2::new(r.left(), y), Pos2::new(r.right(), y)],
            Stroke::new(1.0, t.hairline),
        );
        panels::properties(app, ui);
        return if selected == 0 { 2 } else { selected };
    }

    let mut tab = if selected == 1 { 1 } else { 2 };
    let tab_h = if closable {
        space::ROW_TOUCH
    } else {
        space::ROW_DESKTOP
    };

    ui.add_space(space::XS);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = space::XS;
        let close_w = if closable { space::ROW_TOUCH + space::XS } else { 0.0 };
        let bar_w = (ui.available_width() - close_w).max(120.0);
        ui.allocate_ui_with_layout(
            Vec2::new(bar_w, tab_h + 4.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                let mut idx = usize::from(tab == 2);
                let labels = [tr("Scene"), tr("Properties")];
                if segmented_bar_full(ui, ("adaptive_tabs", closable), &labels, &mut idx, tab_h) {
                    tab = if idx == 1 { 2 } else { 1 };
                }
            },
        );
        if closable
            && icon_button(
                ui,
                Some(Icon::Close),
                "",
                false,
                Vec2::splat(space::ROW_TOUCH),
            )
            .on_hover_text(tr("Close"))
            .clicked()
        {
            tab = 0;
        }
    });

    if tab == 0 {
        return 0;
    }

    hairline_sep(ui);
    if tab == 2 {
        panels::properties(app, ui);
    } else {
        egui::ScrollArea::vertical()
            .id_salt("adaptive_outliner_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| panels::outliner(app, ui));
    }
    tab
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ViewportLayout {
    DesktopWide,
    DesktopRegular,
    MobilePortrait,
    MobileLandscape,
}

impl ViewportLayout {
    pub fn classify(app: &App, size: Vec2, touch: bool) -> Self {
        match app.prefs.ui_style {
            UiStyle::Desktop => {
                if !touch && size.x >= 1240.0 {
                    Self::DesktopWide
                } else {
                    Self::DesktopRegular
                }
            }
            UiStyle::Mobile => {
                if size.x > size.y {
                    Self::MobileLandscape
                } else {
                    Self::MobilePortrait
                }
            }
            UiStyle::Auto => match LayoutClass::classify(size.x, size.y, touch) {
                LayoutClass::Compact => {
                    if size.x > size.y {
                        Self::MobileLandscape
                    } else {
                        Self::MobilePortrait
                    }
                }
                LayoutClass::Regular => {
                    if !touch && size.x >= 1240.0 {
                        Self::DesktopWide
                    } else {
                        Self::DesktopRegular
                    }
                }
                LayoutClass::Wide => Self::DesktopWide,
            },
        }
    }

    pub fn is_desktop(self) -> bool {
        matches!(self, Self::DesktopWide | Self::DesktopRegular)
    }
}

fn paint_safe_area(ctx: &egui::Context) {
    let full = ctx.input(|i| i.viewport_rect());
    let content = ctx.content_rect();
    if full == content {
        return;
    }
    let p = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Background,
        egui::Id::unique("atlas_safe_area"),
    ));
    let c = tokens::ctx(ctx).bg_panel;
    p.rect_filled(
        Rect::from_min_max(full.min, Pos2::new(full.max.x, content.min.y)),
        0.0,
        c,
    );
    p.rect_filled(
        Rect::from_min_max(Pos2::new(full.min.x, content.max.y), full.max),
        0.0,
        c,
    );
    p.rect_filled(
        Rect::from_min_max(full.min, Pos2::new(content.min.x, full.max.y)),
        0.0,
        c,
    );
    p.rect_filled(
        Rect::from_min_max(Pos2::new(content.max.x, full.min.y), full.max),
        0.0,
        c,
    );
}

/// Quiet exit pill when Clean View (F11) hides all studio chrome.
pub fn clean_exit_button(app: &mut App, ctx: &egui::Context) {
    let t = tokens::ctx(ctx);
    let touch = is_touch_ui(ctx);
    let content = ctx.content_rect();
    let sr = safe_rect(ctx);
    let rx = (sr.right() - content.right()) - space::SM;
    let ty = (sr.top() - content.top()) + space::SM;
    egui::Area::new(egui::Id::unique("clean_exit"))
        .anchor(Align2::RIGHT_TOP, Vec2::new(rx, ty))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            popup_frame(&t, radius::CARD, Margin::same(4)).show(ui, |ui| {
                let btn = icon_button(
                    ui,
                    Some(Icon::FrameAll),
                    tr("Show panels"),
                    false,
                    Vec2::new(0.0, if touch { space::ROW_TOUCH } else { space::ROW_DESKTOP }),
                );
                let btn = if touch {
                    btn
                } else {
                    btn.on_hover_text(tr("Leave the clean view (F11)"))
                };
                if btn.clicked() {
                    app.clean_view = false;
                }
            });
        });
}

/// Main unified shell entry point for Desktop and Mobile.
pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let mut side = MobileSide::from_u8(app.prefs.adaptive_side);
    let mut timeline_open = app.prefs.adaptive_timeline;

    // Apply workspace / selftest panel hints cleanly without clobbering unrelated flags.
    match app.ui_state.ux.panel_hint.take() {
        Some(crate::ux::PanelHint::Close) => {
            side = None;
            timeline_open = false;
        }
        Some(crate::ux::PanelHint::Timeline) => {
            timeline_open = true;
        }
        Some(crate::ux::PanelHint::Properties) => {
            side = Some(MobileSide::Properties);
            app.prefs.show_sidebar = true;
        }
        Some(crate::ux::PanelHint::Outliner) => {
            side = Some(MobileSide::Objects);
            app.prefs.show_sidebar = true;
        }
        None => {}
    }

    if app.clean_view {
        ctx.data_mut(|d| {
            d.insert_temp(egui::Id::unique("atlas_is_mobile"), false);
            d.insert_temp(egui::Id::unique("mobile_top_inset"), 0.0_f32);
            d.insert_temp(egui::Id::unique("mobile_bottom_inset"), 0.0_f32);
            d.insert_temp(egui::Id::unique("right_drawer_inset"), 0.0_f32);
            d.insert_temp(egui::Id::unique("atlas_toast_top"), space::SM);
        });
        clean_exit_button(app, &ctx);
        egui::CentralPanel::no_frame().show(ui, |ui| crate::viewport::show(app, ui));
        return;
    }

    let content = ctx.content_rect();
    let size = content.size();
    let touch_id = egui::Id::unique("adaptive_touch_seen");
    if ctx.input(|i| i.any_touches()) {
        ctx.data_mut(|d| d.insert_temp(touch_id, true));
    }
    let touch = app.prefs.touch
        || ctx
            .data(|d| d.get_temp::<bool>(touch_id))
            .unwrap_or(false);
    let layout = ViewportLayout::classify(app, size, touch);
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique("atlas_is_mobile"), !layout.is_desktop()));

    paint_safe_area(&ctx);

    if layout.is_desktop() {
        show_desktop(app, ui, layout, &mut side, &mut timeline_open);
    } else {
        show_mobile(app, ui, layout, &mut side, &mut timeline_open);
    }

    // Keep timeline & side preferences synchronized everywhere.
    app.prefs.adaptive_side = MobileSide::to_u8(side);
    app.prefs.adaptive_timeline = timeline_open;
    app.prefs.show_timeline = timeline_open;
}

fn show_desktop(
    app: &mut App,
    ui: &mut egui::Ui,
    layout: ViewportLayout,
    side: &mut Option<MobileSide>,
    timeline_open: &mut bool,
) {
    let ctx = ui.ctx().clone();
    let t = tokens::of(ui);
    let size = ctx.content_rect().size();

    let mut open_scene = false;
    let header_bottom = top_bar::show_desktop(app, ui, timeline_open, &mut open_scene);
    if open_scene {
        *side = Some(MobileSide::Objects);
        app.prefs.show_sidebar = true;
    }

    if app.prefs.show_status {
        status_bar::show(app, ui);
    }

    if app.prefs.show_toolbar {
        tool_rail::show_desktop(app, ui);
    }

    if app.prefs.show_sidebar {
        let panel = if app.prefs.panels_left {
            egui::Panel::left("atlas_desktop_sidebar_left")
        } else {
            egui::Panel::right("atlas_desktop_sidebar_right")
        };
        let frame = egui::Frame::NONE
            .fill(t.bg_panel)
            .inner_margin(Margin::symmetric(space::SM as i8, 4));
        let response = panel
            .resizable(true)
            .default_size(app.prefs.panel_width.clamp(260.0, 420.0))
            .size_range(250.0..=(size.x * 0.4).max(280.0))
            .frame(frame)
            .show(ui, |ui| {
                let next = inspector(
                    app,
                    ui,
                    MobileSide::to_u8(*side),
                    false,
                    layout == ViewportLayout::DesktopWide,
                );
                *side = MobileSide::from_u8(next);
            });
        let rect = response.response.rect;
        app.prefs.panel_width = rect.width();
        let edge_x = if app.prefs.panels_left {
            rect.right() - 0.5
        } else {
            rect.left() + 0.5
        };
        ui.painter().line_segment(
            [Pos2::new(edge_x, rect.top()), Pos2::new(edge_x, rect.bottom())],
            Stroke::new(1.0, t.hairline),
        );
    }

    if *timeline_open {
        timeline::show_desktop(app, ui);
    }
    if app.mode != Mode::Object {
        mode_strip::show_desktop(app, ui);
    }

    // Desktop viewport insets: top bar is docked, so viewport top inset is 0!
    let toast_top = header_bottom - ctx.content_rect().top() + space::SM;
    ctx.data_mut(|d| {
        d.insert_temp(egui::Id::unique("mobile_top_inset"), 0.0_f32);
        d.insert_temp(egui::Id::unique("mobile_bottom_inset"), 0.0_f32);
        d.insert_temp(egui::Id::unique("right_drawer_inset"), 0.0_f32);
        d.insert_temp(egui::Id::unique("atlas_toast_top"), toast_top);
    });

    let mut view = Rect::NOTHING;
    egui::CentralPanel::no_frame().show(ui, |ui| {
        crate::viewport::show(app, ui);
        view = ui.max_rect();
    });

    // Desktop elastic vertical rails only in Sculpt / Paint modes
    if matches!(app.mode, Mode::Sculpt | Mode::Paint) {
        show_contextual_elastic_rails(app, &ctx, view, view.top() + 42.0, view.bottom() - 12.0, false, false);
    }
}

fn show_mobile(
    app: &mut App,
    ui: &mut egui::Ui,
    layout: ViewportLayout,
    side: &mut Option<MobileSide>,
    timeline_open: &mut bool,
) {
    let ctx = ui.ctx().clone();
    let content = ctx.content_rect();
    let safe = safe_rect(&ctx);
    let ins = safe_insets(&ctx);
    let is_landscape = layout == ViewportLayout::MobileLandscape;
    let portrait_sheet_open = !is_landscape && side.is_some();
    let landscape_drawer_open = is_landscape && side.is_some();

    // Godot layout: the tool rail keeps its own strip on the left, so the
    // 3D view (and its gizmos) and the timeline start to the right of it.
    let home_open_now = app.ui_state.welcome || app.ui_state.home_open;
    if !home_open_now {
        egui::Panel::left("atlas_godot_rail_reserve")
            .resizable(false)
            .exact_size(ins.left + crate::ui::godot_shell::RAIL_W)
            .frame(egui::Frame::NONE)
            .show(ui, |_| {});
    }

    // Portrait Deep Sheet reserves viewport height minus the 18pt rounded top overlap
    // so the 3D scene centers cleanly in the upper half AND bleeds behind the 18pt curved corners!
    let portrait_sheet_h = if portrait_sheet_open {
        let h = mobile_deck::portrait_sheet_height(&ctx);
        let reserve = (h - f32::from(radius::SHEET_TOP)).max(120.0);
        egui::Panel::bottom("atlas_mobile_deep_sheet_reserve")
            .resizable(false)
            .exact_size(reserve)
            .frame(egui::Frame::NONE)
            .show(ui, |_| {});
        h
    } else {
        if *timeline_open {
            let mut close_tl = false;
            timeline::show_mobile(app, ui, &mut close_tl);
            if close_tl {
                *timeline_open = false;
            }
        }
        0.0
    };

    // Pre-seed insets for viewport HUD / Nav Gizmo before CentralPanel paints viewport
    let prev_top = ctx
        .data(|d| d.get_temp::<f32>(egui::Id::unique("mobile_top_inset")))
        .unwrap_or(ins.top + space::HEADER_TOUCH + space::SM);
    let prev_bot = if portrait_sheet_open {
        f32::from(radius::SHEET_TOP) + space::XS
    } else {
        ctx.data(|d| d.get_temp::<f32>(egui::Id::unique("mobile_bottom_inset")))
            .unwrap_or(ins.bottom + 62.0)
    };
    let expected_drawer_w = if landscape_drawer_open {
        (320.0_f32 + ins.right).min(content.width() * 0.62)
    } else {
        0.0
    };
    ctx.data_mut(|d| {
        d.insert_temp(egui::Id::unique("mobile_top_inset"), prev_top);
        d.insert_temp(egui::Id::unique("mobile_bottom_inset"), prev_bot);
        d.insert_temp(egui::Id::unique("right_drawer_inset"), expected_drawer_w);
    });

    let mut view = Rect::NOTHING;
    egui::CentralPanel::no_frame().show(ui, |ui| {
        crate::viewport::show(app, ui);
        view = ui.max_rect();
    });

    // Portrait Rounded-Top Deep Sheet (18pt curved corners painted cleanly over the 3D viewport!)
    if portrait_sheet_open {
        mobile_deck::show_portrait_sheet_overlay(app, &ctx, content, portrait_sheet_h, side);
    }

    // Landscape Right-Edge 320pt Overlay Drawer
    let drawer_w = if landscape_drawer_open {
        mobile_deck::show_landscape_drawer(app, &ctx, content, side)
    } else {
        0.0
    };

    // Safe open viewport rect inside screen insets and outside any open landscape drawer.
    let safe_right = if drawer_w > 0.0 {
        (content.right() - drawer_w).min(safe.right())
    } else {
        safe.right()
    };
    let safe_bottom = view.bottom().min(safe.bottom());
    let open_safe = Rect::from_min_max(
        Pos2::new(safe.left(), safe.top()),
        Pos2::new(safe_right.max(safe.left() + 120.0), safe_bottom.max(safe.top() + 120.0)),
    );

    // The projects screen covers the whole view: the floating buttons of the
    // editor (mode, add, undo / redo / menu, Scene…) must not be drawn on top
    // of it (they hid its title and buttons on phones).
    let home_open = app.ui_state.welcome || app.ui_state.home_open;
    if home_open {
        ctx.data_mut(|d| {
            d.insert_temp(egui::Id::unique("mobile_top_inset"), 0.0_f32);
            d.insert_temp(egui::Id::unique("mobile_bottom_inset"), 0.0_f32);
            d.insert_temp(egui::Id::unique("right_drawer_inset"), drawer_w);
            d.insert_temp(egui::Id::unique("atlas_toast_top"), space::SM);
        });
        return;
    }

    // Always-visible Mobile Top Corners ([Mode v][+] left, [Undo][Redo][...] right).
    // Keep [Undo | Redo | Menu] visible even when Landscape drawer is open (anchored inside open_safe).
    // Godot layout: tool rail (left), mode pill (top left), floating bar (top right).
    crate::ui::godot_shell::show_rail(app, &ctx, safe);
    let view_safe = Rect::from_min_max(Pos2::new(view.left().max(open_safe.left()), open_safe.top()), open_safe.max);
    let bar_bottom = crate::ui::godot_shell::show_top_bar(app, &ctx, view_safe, timeline_open, side);
    let bar_w = ctx.memory(|m| m.area_rect(egui::Id::unique("godot_top_bar"))).map_or(560.0, |r| r.width());
    let room = view_safe.width() - bar_w - space::SM * 3.0;
    // Too narrow for both side by side: the pill goes under the bar.
    let pill_view = if room < 130.0 {
        Rect::from_min_max(Pos2::new(view_safe.left(), bar_bottom), view_safe.max)
    } else {
        view_safe
    };
    let pill_bottom = crate::ui::godot_shell::show_mode_pill(app, &ctx, pill_view, if room < 130.0 { view_safe.width() - 16.0 } else { room });
    let top_inset = (bar_bottom.max(pill_bottom) - content.top()).max(0.0);

    // Tap-to-place hint banner if placing a newly added object
    if app.mode != Mode::Object || app.active().is_none() {
        app.place_on_tap = false;
    }
    let placing = app.place_on_tap && !portrait_sheet_open && !landscape_drawer_open;
    if placing {
        mobile_deck::show_place_banner(app, &ctx, open_safe, top_inset);
    }

    // Bottom Deck (hidden when Portrait Deep Sheet or Compact Timeline is open)
    let bottom_inset = if !portrait_sheet_open && !*timeline_open {
        mobile_deck::show_bottom_deck(app, &ctx, open_safe, side, *timeline_open)
    } else {
        0.0
    };

    // Contextual Elastic Vertical Touch Rails (auto-hidden when sheet/drawer/placing active!)
    let sheet_any = side.is_some();
    let look_mode = mobile_deck::get_look_mode(&ctx);
    let task = MobileTask::current(app, *timeline_open, look_mode);
    if !sheet_any && !placing && !matches!(task, MobileTask::Animate | MobileTask::Look) {
        let rail_top = (safe.top() + 66.0).max(content.top() + top_inset + space::SM);
        let rail_bot = (safe.bottom() - 72.0).min(open_safe.bottom() - bottom_inset - space::SM);
        show_contextual_elastic_rails(
            app,
            &ctx,
            view_safe,
            rail_top,
            rail_bot,
            is_landscape,
            true,
        );
    }

    // Touch-native drill-down modal menu sheet (zero hover cascades, scrim-backed)
    mobile_menu::show(app, &ctx, side, timeline_open);

    ctx.data_mut(|d| {
        d.insert_temp(egui::Id::unique("mobile_top_inset"), top_inset);
        d.insert_temp(egui::Id::unique("mobile_bottom_inset"), bottom_inset);
        d.insert_temp(egui::Id::unique("right_drawer_inset"), drawer_w);
        d.insert_temp(egui::Id::unique("atlas_toast_top"), top_inset + space::SM);
    });
}

/// Strictly contextual Elastic Vertical Touch Rails (`ui::scrub::elastic_touch_rail`).
/// - Sculpt: Radius + Strength
/// - Paint: Size + Strength
/// - Pose (Mobile): Frame + Speed
/// - Edit (Mobile): Bevel width (if Bevel modifier exists) + Proportional radius (if `mt.prop_on`); else hidden!
/// - Object (Mobile): ONLY when selected AND (`tool == Scale/Rotate` or active Bevel modifier); else hidden!
#[allow(clippy::too_many_arguments)]
fn show_contextual_elastic_rails(
    app: &mut App,
    ctx: &egui::Context,
    view: Rect,
    top_floor: f32,
    bottom_ceil: f32,
    compact_landscape: bool,
    mobile: bool,
) {
    let bevel_idx = app.active().and_then(|id| {
        app.scene
            .get(id)
            .and_then(|o| o.modifiers.iter().position(|m| matches!(m.kind, ModKind::Bevel { .. })))
    });

    enum RailPlan {
        None,
        Sculpt,
        Paint,
        Pose,
        Edit { bevel: Option<usize>, prop: bool },
        ObjBevel(usize),
        ObjTransform,
    }

    let plan = match app.mode {
        Mode::Sculpt => RailPlan::Sculpt,
        Mode::Paint => RailPlan::Paint,
        Mode::Pose if mobile => RailPlan::Pose,
        Mode::Edit if mobile => {
            let prop = app.mt.prop_on;
            if bevel_idx.is_some() || prop {
                RailPlan::Edit {
                    bevel: bevel_idx,
                    prop,
                }
            } else {
                RailPlan::None
            }
        }
        Mode::Object if mobile => {
            if app.active().is_none() {
                RailPlan::None
            } else if let Some(bi) = bevel_idx {
                RailPlan::ObjBevel(bi)
            } else if matches!(app.tool, Tool::Scale | Tool::Rotate) {
                RailPlan::ObjTransform
            } else {
                RailPlan::None
            }
        }
        _ => RailPlan::None,
    };

    let rail_count: usize = match plan {
        RailPlan::None => return,
        RailPlan::Edit { bevel, prop } => usize::from(bevel.is_some()) + usize::from(prop),
        _ => 2,
    };
    if rail_count == 0 {
        return;
    }

    let t = tokens::ctx(ctx);
    let short_screen = compact_landscape || ctx.content_rect().height() <= 390.0;
    let default_cap_h = if short_screen { 96.0 } else { 124.0 };
    let caption_h = if short_screen { 14.0 } else { 16.0 };
    let gap = if short_screen { 8.0 } else { 14.0 };
    let top_min = top_floor.max(view.top() + 8.0);
    let avail_h = bottom_ceil - top_min;
    let gaps_h = gap * (rail_count.saturating_sub(1) as f32);
    let per_slot = (avail_h - gaps_h) / rail_count as f32;
    let cap_h = (per_slot - caption_h).min(default_cap_h);
    if cap_h < 60.0 {
        return;
    }
    let rail_h = cap_h + caption_h;
    let total_h = rail_h * rail_count as f32 + gaps_h;
    let y0 = top_min + (avail_h - total_h).max(0.0) * 0.5;
    let x0 = view.left() + 8.0;

    let dodge_id = egui::Id::unique("elastic_rail_dodge");
    let (prev_top_drag, prev_bot_drag): (f32, f32) =
        ctx.data(|d| d.get_temp(dodge_id)).unwrap_or((0.0, 0.0));

    let mut next_top_drag = 0.0_f32;
    let mut next_bot_drag = 0.0_f32;
    // Active drag callout chip: (anchor, label, value_text, fine_mode)
    let mut active_callout: Option<(Pos2, String, String, bool)> = None;

    #[derive(Clone, Copy)]
    enum RailTarget {
        SculptRadius,
        SculptStrength,
        PaintSize,
        PaintStrength,
        PoseFrame,
        PoseSpeed,
        BevelWidth(atlas_core::scene::ObjId, usize),
        PropRadius,
        ObjScale(atlas_core::scene::ObjId),
        ObjRotZ(atlas_core::scene::ObjId),
    }

    struct RailSpec {
        id: &'static str,
        icon: Icon,
        label: &'static str,
        min: f32,
        max: f32,
        step: f32,
        default_val: f32,
        perceptual: bool,
        suffix: &'static str,
        decimals: usize,
        target: RailTarget,
    }

    let read_rail = |app: &App, target: RailTarget| -> f32 {
        match target {
            RailTarget::SculptRadius => app.sculpt.radius,
            RailTarget::SculptStrength => app.sculpt.strength,
            RailTarget::PaintSize => app.paint.size,
            RailTarget::PaintStrength => app.paint.strength,
            RailTarget::PoseFrame => app.frame,
            RailTarget::PoseSpeed => app.scene.play_speed,
            RailTarget::BevelWidth(id, bi) => match app
                .scene
                .get(id)
                .and_then(|o| o.modifiers.get(bi))
                .map(|m| &m.kind)
            {
                Some(ModKind::Bevel { width, .. }) => *width,
                _ => 0.0,
            },
            RailTarget::PropRadius => app.mt.prop_radius,
            RailTarget::ObjScale(id) => app.scene.get(id).map_or(1.0, |o| {
                ((o.scale.x.abs() + o.scale.y.abs() + o.scale.z.abs()) / 3.0).clamp(0.05, 10.0)
            }),
            RailTarget::ObjRotZ(id) => app.scene.get(id).map_or(0.0, |o| o.rotation.z),
        }
    };

    let write_rail = |app: &mut App, target: RailTarget, v: f32, stopped: bool| {
        match target {
            RailTarget::SculptRadius => app.sculpt.radius = v,
            RailTarget::SculptStrength => app.sculpt.strength = v,
            RailTarget::PaintSize => app.paint.size = v,
            RailTarget::PaintStrength => app.paint.strength = v,
            RailTarget::PoseFrame => app.set_frame(v),
            RailTarget::PoseSpeed => app.scene.play_speed = v,
            RailTarget::BevelWidth(id, bi) => {
                if let Some(ModKind::Bevel { width, .. }) = app
                    .scene
                    .get_mut(id)
                    .and_then(|o| o.modifiers.get_mut(bi))
                    .map(|m| &mut m.kind)
                {
                    *width = v;
                }
                if stopped {
                    app.label("Modifier");
                }
            }
            RailTarget::PropRadius => app.mt.prop_radius = v,
            RailTarget::ObjScale(id) => {
                if let Some(o) = app.scene.get_mut(id) {
                    // Preserve non-uniform scale aspect ratios instead of flattening to splat.
                    let prev_mean = (o.scale.x.abs() + o.scale.y.abs() + o.scale.z.abs()) / 3.0;
                    if prev_mean > 1e-4 {
                        o.scale *= v / prev_mean;
                    } else {
                        o.scale = glam::Vec3::splat(v);
                    }
                }
                if stopped {
                    app.label("Transform");
                }
            }
            RailTarget::ObjRotZ(id) => {
                if let Some(o) = app.scene.get_mut(id) {
                    o.rotation.z = v;
                }
                if stopped {
                    app.label("Transform");
                }
            }
        }
    };

    let mut specs: Vec<RailSpec> = Vec::with_capacity(2);
    match plan {
        RailPlan::None => {}
        RailPlan::Sculpt => {
            specs.push(RailSpec {
                id: "er_sculpt_radius",
                icon: Icon::Radius,
                label: "Radius",
                min: 0.05,
                max: 5.0,
                step: 0.05,
                default_val: 0.5,
                perceptual: true,
                suffix: " m",
                decimals: 2,
                target: RailTarget::SculptRadius,
            });
            specs.push(RailSpec {
                id: "er_sculpt_strength",
                icon: Icon::Droplet,
                label: "Strength",
                min: 0.0,
                max: 1.0,
                step: 0.02,
                default_val: 0.5,
                perceptual: false,
                suffix: "",
                decimals: 2,
                target: RailTarget::SculptStrength,
            });
        }
        RailPlan::Paint => {
            specs.push(RailSpec {
                id: "er_paint_size",
                icon: Icon::Radius,
                label: "Size",
                min: 3.0,
                max: 200.0,
                step: 1.0,
                default_val: 32.0,
                perceptual: true,
                suffix: " px",
                decimals: 0,
                target: RailTarget::PaintSize,
            });
            specs.push(RailSpec {
                id: "er_paint_strength",
                icon: Icon::Droplet,
                label: "Strength",
                min: 0.0,
                max: 1.0,
                step: 0.02,
                default_val: 1.0,
                perceptual: false,
                suffix: "",
                decimals: 2,
                target: RailTarget::PaintStrength,
            });
        }
        RailPlan::Pose => {
            let fmin = app.scene.frame_start as f32;
            let fmax = (app.scene.frame_end as f32).max(fmin + 1.0);
            specs.push(RailSpec {
                id: "er_pose_frame",
                icon: Icon::Timeline,
                label: "Frame",
                min: fmin,
                max: fmax,
                step: 1.0,
                default_val: fmin,
                perceptual: false,
                suffix: "",
                decimals: 0,
                target: RailTarget::PoseFrame,
            });
            specs.push(RailSpec {
                id: "er_pose_speed",
                icon: Icon::Play,
                label: "Speed",
                min: 0.1,
                max: 4.0,
                step: 0.1,
                default_val: 1.0,
                perceptual: false,
                suffix: "x",
                decimals: 1,
                target: RailTarget::PoseSpeed,
            });
        }
        RailPlan::Edit { bevel, prop } => {
            if let (Some(bi), Some(id)) = (bevel, app.active()) {
                specs.push(RailSpec {
                    id: "er_edit_bevel",
                    icon: Icon::Bevel,
                    label: "Bevel",
                    min: 0.0,
                    max: 1.0,
                    step: 0.01,
                    default_val: 0.1,
                    perceptual: false,
                    suffix: "",
                    decimals: 2,
                    target: RailTarget::BevelWidth(id, bi),
                });
            }
            if prop {
                specs.push(RailSpec {
                    id: "er_edit_prop_rad",
                    icon: Icon::Radius,
                    label: "Radius",
                    min: 0.1,
                    max: 10.0,
                    step: 0.05,
                    default_val: 1.0,
                    perceptual: true,
                    suffix: " m",
                    decimals: 2,
                    target: RailTarget::PropRadius,
                });
            }
        }
        RailPlan::ObjBevel(bi) => {
            if let Some(id) = app.active() {
                specs.push(RailSpec {
                    id: "er_obj_bevel",
                    icon: Icon::Bevel,
                    label: "Bevel",
                    min: 0.0,
                    max: 1.0,
                    step: 0.01,
                    default_val: 0.1,
                    perceptual: false,
                    suffix: "",
                    decimals: 2,
                    target: RailTarget::BevelWidth(id, bi),
                });
                specs.push(RailSpec {
                    id: "er_obj_scale",
                    icon: Icon::Scale,
                    label: "Scale",
                    min: 0.1,
                    max: 5.0,
                    step: 0.05,
                    default_val: 1.0,
                    perceptual: true,
                    suffix: "",
                    decimals: 2,
                    target: RailTarget::ObjScale(id),
                });
            }
        }
        RailPlan::ObjTransform => {
            if let Some(id) = app.active() {
                specs.push(RailSpec {
                    id: "er_scale",
                    icon: Icon::Scale,
                    label: "Scale",
                    min: 0.1,
                    max: 5.0,
                    step: 0.05,
                    default_val: 1.0,
                    perceptual: true,
                    suffix: "",
                    decimals: 2,
                    target: RailTarget::ObjScale(id),
                });
                specs.push(RailSpec {
                    id: "er_rotz",
                    icon: Icon::Rotate,
                    label: "Rotation",
                    min: -180.0,
                    max: 180.0,
                    step: 1.0,
                    default_val: 0.0,
                    perceptual: false,
                    suffix: "\u{00B0}",
                    decimals: 0,
                    target: RailTarget::ObjRotZ(id),
                });
            }
        }
    }

    if specs.is_empty() {
        return;
    }

    egui::Area::new(egui::Id::unique("atlas_elastic_rails"))
        .fixed_pos(Pos2::new(x0, y0))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = gap;
            let paired = specs.len() == 2;
            for (idx, spec) in specs.iter().enumerate() {
                let (dodge, receded) = if !paired {
                    (0.0, false)
                } else if idx == 0 {
                    (-prev_bot_drag, prev_bot_drag > 0.0)
                } else {
                    (prev_top_drag, prev_top_drag > 0.0)
                };
                let mut val = read_rail(app, spec.target);
                let out = elastic_touch_rail_with_height(
                    ui,
                    (spec.id, app.active()),
                    spec.icon,
                    tr(spec.label),
                    &mut val,
                    spec.min,
                    spec.max,
                    spec.step,
                    spec.default_val,
                    spec.perceptual,
                    spec.suffix,
                    short_screen,
                    Some(cap_h),
                    dodge,
                    receded,
                );
                let changed = out.response.changed();
                let stopped = out.response.drag_stopped();
                if changed || stopped {
                    write_rail(app, spec.target, val, stopped);
                }
                if idx == 0 {
                    next_top_drag = out.dodge_request;
                } else {
                    next_bot_drag = out.dodge_request;
                }
                if out.dragging && active_callout.is_none() {
                    let display = read_rail(app, spec.target);
                    let formatted = format!("{display:.prec$}{}", spec.suffix, prec = spec.decimals);
                    active_callout = Some((out.callout_anchor, tr(spec.label).to_string(), formatted, out.fine));
                }
            }
        });

    ctx.data_mut(|d| d.insert_temp(dodge_id, (next_top_drag, next_bot_drag)));

    if let Some((pos, lbl, val, fine)) = active_callout {
        let frame = popup_frame(&t, radius::PANEL, Margin::symmetric(10, 6))
            .stroke(Stroke::new(1.0, if fine { t.accent } else { t.hairline }));
        egui::Area::new(egui::Id::unique("atlas_rail_callout"))
            .fixed_pos(Pos2::new(pos.x, pos.y - 16.0))
            .order(egui::Order::Tooltip)
            .interactable(false)
            .show(ctx, |ui| {
                let ir = frame.show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = space::SM;
                        ui.label(
                            RichText::new(lbl)
                                .size(type_scale::BODY)
                                .color(t.ink_secondary),
                        );
                        ui.label(
                            RichText::new(val)
                                .monospace()
                                .size(type_scale::BODY)
                                .color(t.ink_primary),
                        );
                        if fine {
                            ui.label(
                                RichText::new("0.1x")
                                    .monospace()
                                    .size(type_scale::META)
                                    .color(t.accent),
                            );
                        }
                    });
                });
                paint_top_edge_line(
                    ui.painter(),
                    ir.response.rect,
                    radius::PANEL,
                    radius::PANEL,
                    1.5,
                    t.shine_top,
                );
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adaptive_preferences_migrate_and_round_trip() {
        let mut prefs: crate::app::Prefs = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(prefs.panel_width, 320.0);
        assert!(!prefs.adaptive_timeline);
        prefs.panel_width = 280.0;
        prefs.timeline_height = 145.0;
        prefs.panels_left = true;
        prefs.adaptive_side = 2;
        prefs.adaptive_timeline = true;
        let restored: crate::app::Prefs =
            serde_json::from_str(&serde_json::to_string(&prefs).unwrap()).unwrap();
        assert_eq!(restored.panel_width, 280.0);
        assert_eq!(restored.timeline_height, 145.0);
        assert!(restored.panels_left && restored.adaptive_timeline);
        assert_eq!(restored.adaptive_side, 2);
    }

    #[test]
    fn side_state_round_trips() {
        for s in [None, Some(MobileSide::Objects), Some(MobileSide::Properties)] {
            assert!(MobileSide::from_u8(MobileSide::to_u8(s)) == s);
        }
    }
}
