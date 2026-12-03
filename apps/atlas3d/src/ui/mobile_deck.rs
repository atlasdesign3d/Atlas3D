//! Maximum-Viewport, Task-Mode-Shifted Mobile UX (`Compact`, Portrait & Landscape).
//! Strictly window-free, ZERO permanent left rail:
//! - Top-Left corner: `[Mode v]` (7 task modes) + `[+]` Add
//! - Top-Right corner: `[Undo]` `[Redo]` `[...]` Menu
//! - Bottom Deck (`52pt`): selection-gated & task-mode-shifted (`>= 44pt` targets)
//! - Portrait Inspector: Full-width bottom Deep Sheet (`46%-56%` height, 4 `44pt+` tabs)
//! - Landscape Inspector: Right-edge `320pt` overlay drawer keeping 3D viewport tall.

use crate::actions::Act;
use crate::app::{App, EditSelMode, Mode, PropsTab, Tool};
use crate::paint_tool::PaintTarget;
use crate::panels;
use crate::tr;
use crate::ui::icons::Icon;
use crate::ui::mode_strip::{
    paint_brush_icon, paint_color_button, sculpt_brush_icon, EDIT_MORE_ACTS,
};
use crate::ui::primitives::{
    dropdown_button_r, hairline_sep, hairline_vsep, icon_button_r, menu_row, paint_top_edge_line,
    primary_cta_r, proportional_segmented_bar, proportional_segmented_bar_r, secondary_button,
    show_capsule,
};
use crate::ui::tokens::{self, radius, space, type_scale};
use crate::ui::top_bar::{main_menu, menu_act_rows, shading_popup};
use atlas_core::paint::PaintBrush;
use atlas_core::sculpt::Brush;
use eframe::egui::{self, Align2, CornerRadius, Margin, Pos2, Rect, RichText, Stroke, Vec2};

/// Active inspector side slot shared with adaptive sidebar/drawer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MobileSide {
    Objects,
    Properties,
}

impl MobileSide {
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            1 => Some(Self::Objects),
            2 => Some(Self::Properties),
            _ => None,
        }
    }

    pub fn to_u8(s: Option<Self>) -> u8 {
        match s {
            None => 0,
            Some(Self::Objects) => 1,
            Some(Self::Properties) => 2,
        }
    }
}

/// Seven task view modes reachable from the Mobile Top-Left `[Mode v]` switcher.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MobileTask {
    Object,
    Edit,
    Sculpt,
    Paint,
    Pose,
    Animate,
    Look,
}

impl MobileTask {
    pub fn current(app: &App, timeline_open: bool, look_mode: bool) -> Self {
        if timeline_open {
            return Self::Animate;
        }
        match app.mode {
            Mode::Edit => Self::Edit,
            Mode::Sculpt => Self::Sculpt,
            Mode::Paint => Self::Paint,
            Mode::Pose => Self::Pose,
            Mode::Object => {
                if look_mode {
                    Self::Look
                } else {
                    Self::Object
                }
            }
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Object => "Object",
            Self::Edit => "Edit",
            Self::Sculpt => "Sculpt",
            Self::Paint => "Paint",
            Self::Pose => "Pose",
            Self::Animate => "Animate",
            Self::Look => "Look",
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Self::Object => Icon::Mesh,
            Self::Edit => Icon::Edit,
            Self::Sculpt => Icon::BrushDraw,
            Self::Paint => Icon::Brush,
            Self::Pose => Icon::Rig,
            Self::Animate => Icon::Timeline,
            Self::Look => Icon::Material,
        }
    }
}

fn look_mode_id() -> egui::Id {
    egui::Id::unique("atlas_mobile_look_mode")
}

pub fn get_look_mode(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(look_mode_id()))
        .unwrap_or(false)
}

pub fn set_look_mode(ctx: &egui::Context, on: bool) {
    ctx.data_mut(|d| d.insert_temp(look_mode_id(), on));
}

fn switch_mobile_task(
    app: &mut App,
    ctx: &egui::Context,
    task: MobileTask,
    timeline_open: &mut bool,
    side: &mut Option<MobileSide>,
) {
    set_look_mode(ctx, task == MobileTask::Look);
    match task {
        MobileTask::Object => {
            *timeline_open = false;
            app.set_object_mode();
        }
        MobileTask::Edit => {
            *timeline_open = false;
            if app.mode != Mode::Edit {
                if app.mode != Mode::Object {
                    app.set_object_mode();
                }
                Act::ToggleEdit.run(app, ctx);
            }
        }
        MobileTask::Sculpt => {
            *timeline_open = false;
            if app.mode != Mode::Sculpt {
                if app.mode != Mode::Object {
                    app.set_object_mode();
                }
                Act::ToggleSculpt.run(app, ctx);
            }
        }
        MobileTask::Paint => {
            *timeline_open = false;
            if app.mode != Mode::Paint {
                if app.mode != Mode::Object {
                    app.set_object_mode();
                }
                Act::TogglePaintTexture.run(app, ctx);
            }
        }
        MobileTask::Pose => {
            *timeline_open = false;
            if app.mode != Mode::Pose {
                if app.mode != Mode::Object {
                    app.set_object_mode();
                }
                Act::TogglePose.run(app, ctx);
            }
        }
        MobileTask::Animate => {
            *timeline_open = true;
            *side = None;
        }
        MobileTask::Look => {
            *timeline_open = false;
            app.set_object_mode();
        }
    }
}

/// Start simple tap-to-place after adding an object on mobile.
fn start_placing(app: &mut App, before: usize) {
    if app.scene.objects.len() > before && app.mode == Mode::Object {
        app.place_on_tap = true;
    }
}

/// Render the always-visible Mobile Top Corners (`[Mode v][+]` top-left, `[Undo][Redo][...]` top-right).
/// Returns the bottom Y inset below the top corners for HUD/Gizmo/Toast clearance.
pub fn show_top_corners(
    app: &mut App,
    ctx: &egui::Context,
    view: Rect,
    timeline_open: &mut bool,
    side: &mut Option<MobileSide>,
    hide_right_cluster: bool,
) -> f32 {
    let t = tokens::ctx(ctx);
    let touch_btn = Vec2::splat(space::ROW_TOUCH);
    let pad = 4i8;
    let margin = space::SM;
    let look_mode = get_look_mode(ctx);
    let cur_task = MobileTask::current(app, *timeline_open, look_mode);

    // Top-Left Cluster: [Mode v] [+] (16pt outer capsule, 4pt pad -> 12pt exact concentric inner!)
    let left_resp = egui::Area::new(egui::Id::unique("mobile_top_left"))
        .fixed_pos(Pos2::new(view.left() + margin, view.top() + margin))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            show_capsule(ui, &t, radius::CAPSULE, Margin::same(pad), |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = space::XS;
                    let mode_btn = dropdown_button_r(
                        ui,
                        Some(cur_task.icon()),
                        tr(cur_task.label()),
                        cur_task != MobileTask::Object,
                        false,
                        Vec2::new(86.0, space::ROW_TOUCH),
                        radius::CAPSULE_IN,
                    );
                    egui::Popup::menu(&mode_btn).show(|ui| {
                        ui.set_min_width(184.0);
                        ui.spacing_mut().interact_size.y = space::ROW_TOUCH;
                        let has_mesh = app.active_object().is_some_and(|o| o.mesh().is_some());
                        let has_arm = app.active_armature_id().is_some();
                        for (task, enabled) in [
                            (MobileTask::Object, true),
                            (MobileTask::Edit, has_mesh || has_arm || app.mode == Mode::Edit),
                            (MobileTask::Sculpt, has_mesh || app.mode == Mode::Sculpt),
                            (MobileTask::Paint, has_mesh || app.mode == Mode::Paint),
                            (MobileTask::Pose, has_arm || app.mode == Mode::Pose),
                            (MobileTask::Animate, true),
                            (MobileTask::Look, true),
                        ] {
                            if menu_row(
                                ui,
                                Some(task.icon()),
                                tr(task.label()),
                                "",
                                cur_task == task,
                                enabled,
                            )
                            .clicked()
                            {
                                switch_mobile_task(app, ui.ctx(), task, timeline_open, side);
                                ui.close();
                            }
                        }
                    });

                    let add_btn = icon_button_r(
                        ui,
                        Some(Icon::Plus),
                        "",
                        app.place_on_tap,
                        touch_btn,
                        radius::CAPSULE_IN,
                    )
                    .on_hover_text(tr("Add"));
                    egui::Popup::menu(&add_btn).show(|ui| {
                        ui.spacing_mut().interact_size.y = space::ROW_TOUCH;
                        let before = app.scene.objects.len();
                        panels::add_menu_items(ui, app);
                        start_placing(app, before);
                    });
                });
            });
        });

    let mut bottom_y = left_resp.response.rect.bottom();

    // Top-Right Cluster: [Undo] [Redo] [...] (16pt outer / 12pt inner concentric capsule)
    if !hide_right_cluster {
        let mut open_scene = false;
        let content = ctx.content_rect();
        let right_offset_x = (view.right() - content.right()) - margin;
        let top_offset_y = (view.top() - content.top()) + margin;
        let right_resp = egui::Area::new(egui::Id::unique("mobile_top_right"))
            .anchor(Align2::RIGHT_TOP, Vec2::new(right_offset_x, top_offset_y))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                show_capsule(ui, &t, radius::CAPSULE, Margin::same(pad), |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = space::XS;
                        let undo = ui.add_enabled_ui(app.history.can_undo(), |ui| {
                            icon_button_r(ui, Some(Icon::Undo), "", false, touch_btn, radius::CAPSULE_IN)
                        });
                        if undo.inner.on_hover_text(tr("Undo")).clicked() {
                            app.undo();
                        }

                        let redo = ui.add_enabled_ui(app.history.can_redo(), |ui| {
                            icon_button_r(ui, Some(Icon::Redo), "", false, touch_btn, radius::CAPSULE_IN)
                        });
                        if redo.inner.on_hover_text(tr("Redo")).clicked() {
                            app.redo();
                        }

                        let menu_btn = icon_button_r(ui, Some(Icon::Menu), "", false, touch_btn, radius::CAPSULE_IN)
                            .on_hover_text(tr("Menu"));
                        egui::Popup::menu(&menu_btn).show(|ui| {
                            ui.spacing_mut().interact_size.y = space::ROW_TOUCH;
                            main_menu(app, ui, &mut open_scene, true);
                        });
                    });
                });
            });
        if open_scene {
            *side = Some(MobileSide::Objects);
            *timeline_open = false;
        }
        bottom_y = bottom_y.max(right_resp.response.rect.bottom());
    }

    (bottom_y - view.top()).max(space::HEADER_TOUCH + space::SM)
}

/// Quiet tap-to-place hint banner when adding an object on mobile.
pub fn show_place_banner(app: &mut App, ctx: &egui::Context, view: Rect, top_inset: f32) {
    let t = tokens::ctx(ctx);
    let max_w = (view.width() - 24.0).clamp(200.0, 380.0);
    egui::Area::new(egui::Id::unique("mobile_place_banner"))
        .fixed_pos(Pos2::new(view.left() + space::SM, view.top() + top_inset + space::SM))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            show_capsule(ui, &t, radius::CAPSULE, Margin::symmetric(10, 4), |ui| {
                ui.set_max_width(max_w);
                ui.horizontal(|ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(tr("Tap to place - drag to move"))
                                .size(type_scale::BODY)
                                .color(t.ink_primary),
                        )
                        .truncate(),
                    );
                    if primary_cta_r(
                        ui,
                        Some(Icon::Check),
                        tr("Done"),
                        Vec2::new(72.0, space::ROW_TOUCH),
                        radius::CAPSULE_IN,
                    )
                    .clicked()
                    {
                        app.place_on_tap = false;
                    }
                });
            });
        });
}

/// Selection-gated & Task-Mode-Shifted Mobile Bottom Deck (`52pt` capsule, `>= 44pt` targets).
/// Returns bottom clearance height reserved over the viewport.
pub fn show_bottom_deck(
    app: &mut App,
    ctx: &egui::Context,
    open_view: Rect,
    side: &mut Option<MobileSide>,
    timeline_open: bool,
) -> f32 {
    if timeline_open {
        return 0.0;
    }
    let t = tokens::ctx(ctx);
    let look_mode = get_look_mode(ctx);
    let task = MobileTask::current(app, timeline_open, look_mode);
    let wide_enough_for_labels = open_view.width() >= 580.0;
    let margin_b = space::SM + 2.0;

    // Ultra-quiet Object mode with NOTHING selected -> bottom-right [Scene] pill only!
    if task == MobileTask::Object && app.selection.is_empty() {
        let content = ctx.content_rect();
        let rx = (open_view.right() - content.right()) - space::SM;
        let by = (open_view.bottom() - content.bottom()) - margin_b;
        let resp = egui::Area::new(egui::Id::unique("mobile_scene_pill"))
            .anchor(Align2::RIGHT_BOTTOM, Vec2::new(rx, by))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                show_capsule(ui, &t, radius::CAPSULE, Margin::same(4), |ui| {
                    if icon_button_r(
                        ui,
                        Some(Icon::Sheet),
                        tr("Scene"),
                        *side == Some(MobileSide::Objects),
                        Vec2::new(88.0, space::ROW_TOUCH),
                        radius::CAPSULE_IN,
                    )
                    .clicked()
                    {
                        *side = Some(MobileSide::Objects);
                    }
                });
            });
        return (open_view.bottom() - resp.response.rect.top()).max(56.0);
    }

    // Centered single 52pt concentric capsule dock (16pt outer, 4pt pad, 12pt inner buttons)
    let content = ctx.content_rect();
    let cx_offset = open_view.center().x - content.center().x;
    let by_offset = (open_view.bottom() - content.bottom()) - margin_b;
    let max_deck_w = (open_view.width() - 16.0).max(200.0);

    let resp = egui::Area::new(egui::Id::unique("mobile_bottom_deck"))
        .anchor(Align2::CENTER_BOTTOM, Vec2::new(cx_offset, by_offset))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            show_capsule(ui, &t, radius::CAPSULE, Margin::same(4), |ui| {
                ui.set_max_width(max_deck_w);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = space::XS;
                    let sq = Vec2::splat(space::ROW_TOUCH);
                    let in_r = radius::CAPSULE_IN;
                    match task {
                        MobileTask::Object => {
                            for (tool, ic, lbl) in [
                                (Tool::Move, Icon::Move, "Move"),
                                (Tool::Rotate, Icon::Rotate, "Rotate"),
                                (Tool::Scale, Icon::Scale, "Scale"),
                            ] {
                                let active = app.tool == tool;
                                let txt = if wide_enough_for_labels { tr(lbl) } else { "" };
                                if icon_button_r(ui, Some(ic), txt, active, sq, in_r)
                                    .on_hover_text(tr(lbl))
                                    .clicked()
                                {
                                    app.tool = if active { Tool::Select } else { tool };
                                }
                            }
                            hairline_vsep(ui, 28.0);
                            let props_on = *side == Some(MobileSide::Properties);
                            if icon_button_r(
                                ui,
                                Some(Icon::Sliders),
                                tr("Props"),
                                props_on,
                                Vec2::new(76.0, space::ROW_TOUCH),
                                in_r,
                            )
                            .on_hover_text(tr("Properties"))
                            .clicked()
                            {
                                *side = if props_on {
                                    None
                                } else {
                                    Some(MobileSide::Properties)
                                };
                            }
                        }
                        MobileTask::Edit => {
                            if app.active_armature_id().is_some() {
                                for (a, ic, lbl) in [
                                    (Act::AddBone, Icon::Plus, "Add Bone"),
                                    (Act::ExtrudeBone, Icon::Extrude, "Extrude"),
                                    (Act::ParentBone, Icon::Constraints, "Parent"),
                                    (Act::Delete, Icon::Trash, "Delete"),
                                ] {
                                    let en = a.enabled(app);
                                    let txt = if wide_enough_for_labels { tr(lbl) } else { "" };
                                    let r = ui.add_enabled_ui(en, |ui| {
                                        icon_button_r(ui, Some(ic), txt, false, sq, in_r)
                                    });
                                    if en && r.inner.on_hover_text(tr(lbl)).clicked() {
                                        a.run(app, ui.ctx());
                                    }
                                }
                            } else {
                                // [V/E/F cycle] [Extrude] [Inset] [Bevel] [More v] [Props]
                                let (mode_short, next_mode) = match app.sel_mode {
                                    EditSelMode::Vertex => ("V", EditSelMode::Edge),
                                    EditSelMode::Edge => ("E", EditSelMode::Face),
                                    EditSelMode::Face => ("F", EditSelMode::Vertex),
                                };
                                let mode_lbl = if wide_enough_for_labels {
                                    match app.sel_mode {
                                        EditSelMode::Vertex => tr("Vertex"),
                                        EditSelMode::Edge => tr("Edge"),
                                        EditSelMode::Face => tr("Face"),
                                    }
                                } else {
                                    mode_short
                                };
                                if icon_button_r(
                                    ui,
                                    Some(Icon::Select),
                                    mode_lbl,
                                    true,
                                    Vec2::new(48.0, space::ROW_TOUCH),
                                    in_r,
                                )
                                .on_hover_text(tr("Cycle Vertex / Edge / Face"))
                                .clicked()
                                {
                                    app.set_edit_sel_mode(next_mode);
                                }

                                for (a, ic, lbl) in [
                                    (Act::Extrude, Icon::Extrude, "Extrude"),
                                    (Act::Inset, Icon::Inset, "Inset"),
                                    (Act::Bevel, Icon::Bevel, "Bevel"),
                                ] {
                                    let en = a.enabled(app);
                                    let txt = if wide_enough_for_labels { tr(lbl) } else { "" };
                                    let r = ui.add_enabled_ui(en, |ui| {
                                        icon_button_r(ui, Some(ic), txt, false, sq, in_r)
                                    });
                                    if en && r.inner.on_hover_text(tr(lbl)).clicked() {
                                        a.run(app, ui.ctx());
                                    }
                                }

                                let more_btn = icon_button_r(
                                    ui,
                                    Some(Icon::More),
                                    if wide_enough_for_labels { tr("More") } else { "" },
                                    false,
                                    sq,
                                    in_r,
                                )
                                .on_hover_text(tr("More"));
                                egui::Popup::menu(&more_btn).show(|ui| {
                                    ui.set_min_width(220.0);
                                    ui.spacing_mut().interact_size.y = space::ROW_TOUCH;
                                    egui::ScrollArea::vertical()
                                        .max_height(300.0)
                                        .show(ui, |ui| {
                                            menu_act_rows(
                                                ui,
                                                app,
                                                &[Act::LoopCut, Act::Knife, Act::Subdivide],
                                            );
                                            hairline_sep(ui);
                                            menu_act_rows(ui, app, EDIT_MORE_ACTS);
                                        });
                                });
                            }

                            let props_on = *side == Some(MobileSide::Properties);
                            if icon_button_r(
                                ui,
                                Some(Icon::Sliders),
                                if wide_enough_for_labels { tr("Props") } else { "" },
                                props_on,
                                sq,
                                in_r,
                            )
                            .on_hover_text(tr("Properties"))
                            .clicked()
                            {
                                *side = if props_on {
                                    None
                                } else {
                                    Some(MobileSide::Properties)
                                };
                            }
                        }
                        MobileTask::Sculpt => {
                            // Two-thumb mobile sculpt deck: Draw, Smooth, Grab | Carve, X, Brushes v (>= 44pt each)
                            let quick_brushes = [Brush::Draw, Brush::Smooth, Brush::Grab];
                            for brush in quick_brushes {
                                let active = app.sculpt.brush == brush;
                                let txt = if wide_enough_for_labels {
                                    tr(brush.name())
                                } else {
                                    ""
                                };
                                if icon_button_r(
                                    ui,
                                    Some(sculpt_brush_icon(brush)),
                                    txt,
                                    active,
                                    sq,
                                    in_r,
                                )
                                .on_hover_text(tr(brush.tip()))
                                .clicked()
                                {
                                    crate::sculpt_tool::brush_action(brush).run(app, ui.ctx());
                                }
                            }
                            hairline_vsep(ui, 28.0);

                            if icon_button_r(
                                ui,
                                None,
                                tr("Carve"),
                                app.sculpt.invert,
                                Vec2::new(54.0, space::ROW_TOUCH),
                                in_r,
                            )
                            .on_hover_text(tr("Invert brush stroke to carve inward (same as holding Shift)"))
                            .clicked()
                            {
                                app.sculpt.invert = !app.sculpt.invert;
                            }

                            if icon_button_r(ui, None, "X", app.sculpt.mirror_x, sq, in_r)
                                .on_hover_text(tr("Mirror X"))
                                .clicked()
                            {
                                app.sculpt.mirror_x = !app.sculpt.mirror_x;
                            }

                            let other_brush = !quick_brushes.contains(&app.sculpt.brush);
                            let brushes_btn = dropdown_button_r(
                                ui,
                                None,
                                tr("Brushes"),
                                other_brush,
                                false,
                                Vec2::new(space::ROW_TOUCH, space::ROW_TOUCH),
                                in_r,
                            )
                            .on_hover_text(tr("Sculpt Settings"));
                            egui::Popup::menu(&brushes_btn).show(|ui| {
                                ui.set_width(256.0);
                                ui.spacing_mut().interact_size.y = space::ROW_TOUCH;
                                egui::ScrollArea::vertical()
                                    .max_height(340.0)
                                    .show(ui, |ui| {
                                        crate::sculpt_tool::toolbar(app, ui);
                                    });
                            });
                        }
                        MobileTask::Paint => {
                            // [Draw] [Erase] [Blur] [Fill] [Color] [Settings v]
                            for brush in [
                                PaintBrush::Draw,
                                PaintBrush::Erase,
                                PaintBrush::Blur,
                                PaintBrush::Fill,
                            ] {
                                let active = app.paint.brush == brush;
                                let txt = if wide_enough_for_labels {
                                    tr(brush.name())
                                } else {
                                    ""
                                };
                                if icon_button_r(
                                    ui,
                                    Some(paint_brush_icon(brush)),
                                    txt,
                                    active,
                                    sq,
                                    in_r,
                                )
                                .on_hover_text(tr(brush.tip()))
                                .clicked()
                                {
                                    app.paint.brush = brush;
                                }
                            }
                            let col_btn = paint_color_button(ui, &mut app.paint.color, sq)
                                .on_hover_text(tr("Brush color"));
                            egui::Popup::menu(&col_btn).show(|ui| {
                                ui.color_edit_button_rgba_unmultiplied(&mut app.paint.color);
                            });

                            let cfg_btn = icon_button_r(ui, Some(Icon::Settings), "", false, sq, in_r)
                                .on_hover_text(tr("Paint"));
                            egui::Popup::menu(&cfg_btn).show(|ui| {
                                ui.set_width(256.0);
                                ui.spacing_mut().interact_size.y = space::ROW_TOUCH;
                                egui::ScrollArea::vertical()
                                    .max_height(320.0)
                                    .show(ui, |ui| {
                                        if menu_row(
                                            ui,
                                            Some(Icon::Material),
                                            tr("Texture"),
                                            "",
                                            app.paint.target == PaintTarget::Texture,
                                            true,
                                        )
                                        .clicked()
                                        {
                                            crate::paint_tool::flush(app);
                                            app.paint.target = PaintTarget::Texture;
                                        }
                                        if menu_row(
                                            ui,
                                            Some(Icon::Mesh),
                                            tr("Vertex Colors"),
                                            "",
                                            app.paint.target == PaintTarget::Vertex,
                                            true,
                                        )
                                        .clicked()
                                        {
                                            crate::paint_tool::flush(app);
                                            app.paint.target = PaintTarget::Vertex;
                                        }
                                        hairline_sep(ui);
                                        crate::paint_tool::toolbar(app, ui);
                                    });
                            });
                        }
                        MobileTask::Pose => {
                            // [Rotate] [Move] [IK] [Key] [Props]
                            for (tool, ic, lbl) in [
                                (Tool::Rotate, Icon::Rotate, "Rotate"),
                                (Tool::Move, Icon::Move, "Move"),
                            ] {
                                let txt = if wide_enough_for_labels { tr(lbl) } else { "" };
                                if icon_button_r(ui, Some(ic), txt, app.tool == tool, sq, in_r)
                                    .on_hover_text(tr(lbl))
                                    .clicked()
                                {
                                    app.tool = tool;
                                }
                            }
                            for (a, ic, lbl) in [
                                (Act::AddIk, Icon::Rig, "IK"),
                                (Act::InsertKey, Icon::Diamond, "Key"),
                            ] {
                                let en = a.enabled(app);
                                let txt = if wide_enough_for_labels { tr(lbl) } else { "" };
                                let r = ui.add_enabled_ui(en, |ui| {
                                    icon_button_r(ui, Some(ic), txt, false, sq, in_r)
                                });
                                if en && r.inner.on_hover_text(tr(a.label())).clicked() {
                                    a.run(app, ui.ctx());
                                }
                            }
                            let props_on = *side == Some(MobileSide::Properties);
                            if icon_button_r(
                                ui,
                                Some(Icon::Sliders),
                                if wide_enough_for_labels { tr("Props") } else { "" },
                                props_on,
                                sq,
                                in_r,
                            )
                            .on_hover_text(tr("Properties"))
                            .clicked()
                            {
                                *side = if props_on {
                                    None
                                } else {
                                    Some(MobileSide::Properties)
                                };
                            }
                        }
                        MobileTask::Look => {
                            // [Shading v] [Camera] [Material / FX] [Render]
                            let shade_btn = dropdown_button_r(
                                ui,
                                Some(Icon::Wireframe),
                                tr("Shading"),
                                false,
                                false,
                                Vec2::new(82.0, space::ROW_TOUCH),
                                in_r,
                            );
                            egui::Popup::menu(&shade_btn).show(|ui| {
                                ui.spacing_mut().interact_size.y = space::ROW_TOUCH;
                                shading_popup(app, ui);
                            });

                            if icon_button_r(
                                ui,
                                Some(Icon::Camera),
                                if wide_enough_for_labels { tr("Camera") } else { "" },
                                app.camera_view,
                                sq,
                                in_r,
                            )
                            .on_hover_text(tr("Camera View"))
                            .clicked()
                            {
                                Act::ViewCamera.run(app, ui.ctx());
                            }

                            let mat_on = *side == Some(MobileSide::Properties)
                                && matches!(
                                    app.ui_state.props_tab,
                                    PropsTab::Material | PropsTab::Render
                                );
                            if icon_button_r(
                                ui,
                                Some(Icon::Material),
                                tr("Look"),
                                mat_on,
                                Vec2::new(72.0, space::ROW_TOUCH),
                                in_r,
                            )
                            .clicked()
                            {
                                app.ui_state.props_tab = PropsTab::Material;
                                *side = if mat_on {
                                    None
                                } else {
                                    Some(MobileSide::Properties)
                                };
                            }

                            if primary_cta_r(
                                ui,
                                Some(Icon::Render),
                                tr("Render"),
                                Vec2::new(84.0, space::ROW_TOUCH),
                                in_r,
                            )
                            .clicked()
                            {
                                Act::RenderImage.run(app, ui.ctx());
                            }
                        }
                        MobileTask::Animate => {}
                    }
                });
            });
        });

    (open_view.bottom() - resp.response.rect.top()).max(56.0)
}

/// Compute the current Portrait Deep Sheet height (compact 49.5% / expanded 74% detent).
pub fn portrait_sheet_height(ctx: &egui::Context) -> f32 {
    let size = ctx.content_rect().size();
    let exp_id = egui::Id::unique("atlas_portrait_sheet_expanded");
    let drag_id = egui::Id::unique("atlas_portrait_sheet_drag_dy");
    let expanded = ctx.data(|d| d.get_temp::<bool>(exp_id)).unwrap_or(false);
    let drag_dy = ctx.data(|d| d.get_temp::<f32>(drag_id)).unwrap_or(0.0);
    let base_frac = if expanded { 0.74 } else { 0.495 };
    let base_h = (size.y * base_frac).clamp(240.0, size.y * 0.78);
    (base_h - drag_dy).clamp(160.0, size.y * 0.80)
}

/// Portrait Full-Width Bottom Deep Sheet painted with 18pt rounded top corners over the
/// 3D viewport, machined 1px curved top specular lip, centered 36x4pt pill grabber, and
/// concentric 12pt/9pt segmented tabs `[Scene | Object | Look | Mods]` + `44x44pt` Close.
pub fn show_portrait_sheet_overlay(
    app: &mut App,
    ctx: &egui::Context,
    content: Rect,
    sheet_h: f32,
    side: &mut Option<MobileSide>,
) {
    let t = tokens::ctx(ctx);
    let exp_id = egui::Id::unique("atlas_portrait_sheet_expanded");
    let drag_id = egui::Id::unique("atlas_portrait_sheet_drag_dy");
    let scene_sub_id = egui::Id::unique("atlas_portrait_scene_sub");

    let mut expanded = ctx.data(|d| d.get_temp::<bool>(exp_id)).unwrap_or(false);
    let mut drag_dy = ctx.data(|d| d.get_temp::<f32>(drag_id)).unwrap_or(0.0);

    let sheet_rect = Rect::from_min_size(
        Pos2::new(content.left(), content.bottom() - sheet_h),
        Vec2::new(content.width(), sheet_h),
    );
    let cr = CornerRadius {
        nw: radius::SHEET_TOP,
        ne: radius::SHEET_TOP,
        sw: 0,
        se: 0,
    };
    let shadow = egui::Shadow {
        offset: [0, if t.dark { -5 } else { -3 }],
        blur: if t.dark { 22 } else { 16 },
        spread: 0,
        color: t.float_shadow_color,
    };
    let frame = egui::Frame::NONE
        .fill(t.bg_panel)
        .stroke(Stroke::new(1.0, t.hairline))
        .corner_radius(cr)
        .shadow(shadow)
        .inner_margin(Margin {
            left: space::SM as i8,
            right: space::SM as i8,
            top: 4,
            bottom: space::XS as i8,
        });

    let mut close_requested = false;
    egui::Area::new(egui::Id::unique("atlas_mobile_deep_sheet"))
        .fixed_pos(sheet_rect.min)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            ui.set_min_size(sheet_rect.size());
            ui.set_max_size(sheet_rect.size());
            let ir = frame.show(ui, |ui| {
                let inner_w = (sheet_rect.width() - space::SM * 2.0).max(160.0);
                let inner_h = (sheet_rect.height() - 8.0).max(120.0);
                ui.set_min_size(Vec2::new(inner_w, inner_h));
                ui.set_max_size(Vec2::new(inner_w, inner_h));
                ui.spacing_mut().interact_size.y = space::ROW_TOUCH;
                ui.spacing_mut().item_spacing.y = space::XS;

                // Centered 36x4pt interactive draggable grabber pill
                let (handle_slot, handle_resp) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), 16.0),
                    egui::Sense::click_and_drag(),
                );
                if handle_resp.hovered() || handle_resp.dragged() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
                }
                if handle_resp.dragged() {
                    drag_dy += handle_resp.drag_delta().y;
                }
                if handle_resp.drag_stopped() {
                    if drag_dy > 56.0 {
                        close_requested = true;
                        expanded = false;
                    } else if drag_dy < -36.0 {
                        expanded = true;
                    } else if drag_dy > 24.0 && expanded {
                        expanded = false;
                    }
                    drag_dy = 0.0;
                } else if handle_resp.clicked() {
                    expanded = !expanded;
                    drag_dy = 0.0;
                }
                let pill_col = if handle_resp.dragged() {
                    t.accent
                } else if handle_resp.hovered() {
                    t.ink_muted
                } else {
                    t.track
                };
                let pill = Rect::from_center_size(handle_slot.center(), Vec2::new(36.0, 4.0));
                ui.painter().rect_filled(pill, CornerRadius::same(2), pill_col);
                handle_resp.on_hover_text(tr("Drag to resize or close"));

                // 4 clean concentric tabs (12pt outer / 9pt inner) [Scene | Object | Look | Mods] + Close
                let mut sheet_tab = match *side {
                    Some(MobileSide::Objects) => 0usize,
                    _ => match app.ui_state.props_tab {
                        PropsTab::Material | PropsTab::Render => 2,
                        PropsTab::Modifiers => 3,
                        PropsTab::Scene => 0,
                        _ => 1,
                    },
                };
                let row_w = ui.available_width();
                let tabs_w = (row_w - space::ROW_TOUCH - space::XS).max(180.0);

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = space::XS;
                    let labels = [
                        tr("Scene"),
                        tr("Object"),
                        tr("Look"),
                        tr("Mods"),
                    ];
                    if proportional_segmented_bar_r(
                        ui,
                        "portrait_sheet_tabs",
                        &labels,
                        &mut sheet_tab,
                        tabs_w,
                        space::ROW_TOUCH,
                        radius::SHEET_TAB_OUT,
                        radius::SHEET_TAB_IN,
                        3.0,
                    ) {
                        match sheet_tab {
                            0 => *side = Some(MobileSide::Objects),
                            1 => {
                                *side = Some(MobileSide::Properties);
                                if !matches!(
                                    app.ui_state.props_tab,
                                    PropsTab::Object | PropsTab::Data | PropsTab::Constraints
                                ) {
                                    app.ui_state.props_tab = PropsTab::Object;
                                }
                            }
                            2 => {
                                *side = Some(MobileSide::Properties);
                                if !matches!(
                                    app.ui_state.props_tab,
                                    PropsTab::Material | PropsTab::Render
                                ) {
                                    app.ui_state.props_tab = PropsTab::Material;
                                }
                            }
                            _ => {
                                *side = Some(MobileSide::Properties);
                                app.ui_state.props_tab = PropsTab::Modifiers;
                            }
                        }
                    }
                    if icon_button_r(
                        ui,
                        Some(Icon::Close),
                        "",
                        false,
                        Vec2::splat(space::ROW_TOUCH),
                        radius::SHEET_TAB_IN,
                    )
                    .on_hover_text(tr("Close"))
                    .clicked()
                    {
                        close_requested = true;
                    }
                });

                if close_requested {
                    return;
                }

                hairline_sep(ui);

                egui::ScrollArea::vertical()
                    .id_salt("mobile_deep_sheet_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().interact_size.y = space::ROW_TOUCH;
                        ui.spacing_mut().item_spacing.y = space::XS;
                        match sheet_tab {
                            0 => {
                                if app.project_bundle.is_some() {
                                    let scene_lbl = app.active_scene_title();
                                    let sb = dropdown_button_r(
                                        ui,
                                        Some(Icon::Sheet),
                                        &scene_lbl,
                                        false,
                                        false,
                                        Vec2::new(ui.available_width(), space::ROW_TOUCH),
                                        radius::CTRL,
                                    );
                                    egui::Popup::menu(&sb).show(|ui| {
                                        ui.spacing_mut().interact_size.y = space::ROW_TOUCH;
                                        crate::ui::top_bar::scene_bundle_popup(app, ui);
                                    });
                                    ui.add_space(space::XS);
                                }
                                let mut sub = ctx
                                    .data(|d| d.get_temp::<usize>(scene_sub_id))
                                    .unwrap_or(0);
                                if app.ui_state.props_tab == PropsTab::Scene
                                    && *side != Some(MobileSide::Objects)
                                {
                                    sub = 1;
                                }
                                let sub_lbls = [tr("Outliner"), tr("World"), tr("Render")];
                                if proportional_segmented_bar(
                                    ui,
                                    "portrait_scene_sub",
                                    &sub_lbls,
                                    &mut sub,
                                    ui.available_width(),
                                    space::ROW_TOUCH,
                                ) {
                                    ctx.data_mut(|d| d.insert_temp(scene_sub_id, sub));
                                    *side = Some(MobileSide::Objects);
                                }
                                ui.add_space(space::XS);
                                match sub {
                                    1 => {
                                        app.ui_state.props_tab = PropsTab::Scene;
                                        panels::properties_body(app, ui);
                                    }
                                    2 => {
                                        app.ui_state.props_tab = PropsTab::Render;
                                        panels::properties_body(app, ui);
                                    }
                                    _ => panels::outliner(app, ui),
                                }
                            }
                            1 => {
                                let mut sub = match app.ui_state.props_tab {
                                    PropsTab::Data => 1,
                                    PropsTab::Constraints => 2,
                                    _ => 0,
                                };
                                let sub_lbls = [
                                    tr("Transform"),
                                    tr("Data"),
                                    tr("Rig"),
                                ];
                                if proportional_segmented_bar(
                                    ui,
                                    "portrait_obj_sub",
                                    &sub_lbls,
                                    &mut sub,
                                    ui.available_width(),
                                    space::ROW_TOUCH,
                                ) {
                                    app.ui_state.props_tab = match sub {
                                        1 => PropsTab::Data,
                                        2 => PropsTab::Constraints,
                                        _ => PropsTab::Object,
                                    };
                                }
                                ui.add_space(space::XS);
                                panels::properties_body(app, ui);
                            }
                            2 => {
                                if app.ui_state.props_tab == PropsTab::Render {
                                    ui.horizontal(|ui| {
                                        if secondary_button(
                                            ui,
                                            Some(Icon::Material),
                                            tr("Material"),
                                            Vec2::new(0.0, space::ROW_TOUCH),
                                        )
                                        .clicked()
                                        {
                                            app.ui_state.props_tab = PropsTab::Material;
                                        }
                                        ui.label(
                                            RichText::new(tr("Render"))
                                                .font(tokens::font_semibold(type_scale::TITLE))
                                                .color(t.ink_primary),
                                        );
                                    });
                                    ui.add_space(space::XS);
                                    panels::properties_body(app, ui);
                                } else {
                                    app.ui_state.props_tab = PropsTab::Material;
                                    panels::properties_body(app, ui);
                                }
                            }
                            _ => {
                                app.ui_state.props_tab = PropsTab::Modifiers;
                                panels::properties_body(app, ui);
                            }
                        }
                    });
            });
            // Machined curved 1px specular lip along the 18pt rounded top edge of the sheet
            paint_top_edge_line(
                ui.painter(),
                ir.response.rect,
                radius::SHEET_TOP,
                radius::SHEET_TOP,
                1.5,
                t.shine_top,
            );
        });

    if close_requested {
        *side = None;
        drag_dy = 0.0;
    }
    ctx.data_mut(|d| {
        d.insert_temp(exp_id, expanded);
        d.insert_temp(drag_id, drag_dy);
    });
}

/// Landscape Right-Edge `320pt` Overlay Drawer so the 3D scene stays tall side-by-side!
pub fn show_landscape_drawer(
    app: &mut App,
    ctx: &egui::Context,
    content: Rect,
    side: &mut Option<MobileSide>,
) -> f32 {
    let t = tokens::ctx(ctx);
    let drawer_w = 320.0_f32.min(content.width() * 0.62);
    let drawer_rect = Rect::from_min_size(
        Pos2::new(content.right() - drawer_w, content.top()),
        Vec2::new(drawer_w, content.height()),
    );
    let frame = egui::Frame::NONE
        .fill(t.bg_panel)
        .inner_margin(Margin::symmetric(space::SM as i8, space::SM as i8));

    egui::Area::new(egui::Id::unique("atlas_mobile_landscape_drawer"))
        .fixed_pos(drawer_rect.min)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            ui.set_min_size(drawer_rect.size());
            ui.set_max_size(drawer_rect.size());
            frame.show(ui, |ui| {
                ui.set_min_size(Vec2::new(
                    drawer_w - space::SM * 2.0,
                    content.height() - space::SM * 2.0,
                ));
                ui.spacing_mut().interact_size.y = space::ROW_TOUCH;
                let cur = MobileSide::to_u8(*side);
                let next = crate::ui::shell::inspector(app, ui, cur, true, false);
                *side = MobileSide::from_u8(next);
            });
            let x = drawer_rect.left() + 0.5;
            ui.painter().line_segment(
                [Pos2::new(x, drawer_rect.top()), Pos2::new(x, drawer_rect.bottom())],
                Stroke::new(1.0, t.hairline),
            );
        });

    drawer_w
}
