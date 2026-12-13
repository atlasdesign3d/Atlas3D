//! Contextual Desktop Bottom Mode Strip (Edit / Sculpt / Paint / Pose).
//! Zero duplicated Select/Move/Rotate/Scale/Add buttons, distinct vector icons
//! per Sculpt brush, and zero competing primary CTAs.

use crate::actions::Act;
use crate::app::{App, EditSelMode, Mode};
use crate::paint_tool::PaintTarget;
use crate::tr;
use crate::ui::icons::Icon;
use crate::ui::primitives::{
    dropdown_button, hairline_vsep, icon_button, menu_row, segmented_bar,
};
use crate::ui::tokens::{self, radius, space};
use crate::ui::top_bar::menu_act_rows;
use atlas_core::paint::PaintBrush;
use atlas_core::sculpt::Brush;
use eframe::egui::{self, Color32, CornerRadius, Margin, Pos2, Sense, Stroke, StrokeKind, Vec2};

/// Dedicated native vector icon for each Sculpt brush.
pub fn sculpt_brush_icon(b: Brush) -> Icon {
    match b {
        Brush::Draw | Brush::ClayStrips | Brush::Layer => Icon::BrushDraw,
        Brush::Smooth => Icon::BrushSmooth,
        Brush::Grab | Brush::SnakeHook => Icon::BrushGrab,
        Brush::Inflate | Brush::Pinch => Icon::BrushInflate,
        Brush::Flatten | Brush::Scrape | Brush::Crease => Icon::BrushFlatten,
        Brush::Mask | Brush::Stamp => Icon::BrushMask,
    }
}

/// Primary 6 Sculpt brushes shown inline on Desktop and Mobile.
pub const PRIMARY_SCULPT_BRUSHES: [Brush; 6] = [
    Brush::Draw,
    Brush::Smooth,
    Brush::Grab,
    Brush::Inflate,
    Brush::Flatten,
    Brush::Mask,
];

/// Secondary Sculpt brushes housed cleanly inside `More v`.
pub const EXTRA_SCULPT_BRUSHES: [Brush; 7] = [
    Brush::ClayStrips,
    Brush::Pinch,
    Brush::Crease,
    Brush::SnakeHook,
    Brush::Layer,
    Brush::Scrape,
    Brush::Stamp,
];

/// Native vector icon for each Paint brush.
pub fn paint_brush_icon(b: PaintBrush) -> Icon {
    match b {
        PaintBrush::Draw => Icon::BrushDraw,
        PaintBrush::Erase => Icon::Close,
        PaintBrush::Blur => Icon::BrushSmooth,
        PaintBrush::Clone => Icon::Duplicate,
        PaintBrush::Fill => Icon::Material,
    }
}

/// Overflow Edit Mesh operations inside the `More v` popover.
pub const EDIT_MORE_ACTS: &[Act] = &[
    Act::Connect,
    Act::Dissolve,
    Act::Fill,
    Act::FillHoles,
    Act::BridgeEdgeLoops,
    Act::SelectEdgeLoop,
    Act::SelectEdgeRing,
    Act::SubdivideSmooth,
    Act::SubdivLevelDown,
    Act::SubdivLevelUp,
    Act::MergeCenter,
    Act::FlipNormals,
    Act::Rip,
    Act::SeparateSelection,
    Act::SlideVertex,
    Act::ToggleProportional,
    Act::RemeshDualContour,
    Act::Delete,
];

/// Compact color-swatch trigger button for Paint mode (desktop and mobile).
pub fn paint_color_button(ui: &mut egui::Ui, rgba: &mut [f32; 4], size: Vec2) -> egui::Response {
    let t = tokens::of(ui);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let cr = CornerRadius::same(radius::CTRL);
    let fill = if resp.hovered() { t.bg_hover } else { t.bg_elevated };
    let border = if resp.hovered() { t.accent_edge } else { t.hairline };
    ui.painter().rect_filled(rect, cr, fill);
    ui.painter()
        .rect_stroke(rect, cr, Stroke::new(1.0, border), StrokeKind::Inside);
    let col = Color32::from_rgb(
        (rgba[0].clamp(0.0, 1.0) * 255.0) as u8,
        (rgba[1].clamp(0.0, 1.0) * 255.0) as u8,
        (rgba[2].clamp(0.0, 1.0) * 255.0) as u8,
    );
    let r = (size.x.min(size.y) * 0.28).clamp(6.0, 11.0);
    let dot_border = Color32::from_rgba_unmultiplied(
        t.ink_primary.r(),
        t.ink_primary.g(),
        t.ink_primary.b(),
        if t.dark { 36 } else { 56 },
    );
    ui.painter().circle_filled(rect.center(), r, col);
    ui.painter()
        .circle_stroke(rect.center(), r, Stroke::new(1.0, dot_border));
    resp
}

/// Docked 36px Desktop Contextual Mode Strip (rendered above Timeline when `mode != Object`).
pub fn show_desktop(app: &mut App, ui: &mut egui::Ui) {
    if app.mode == Mode::Object {
        return;
    }
    let t = tokens::of(ui);
    let frame = egui::Frame::NONE
        .fill(t.bg_panel)
        .inner_margin(Margin::symmetric(space::SM as i8, 4));

    let resp = egui::Panel::bottom("atlas_desktop_mode_strip")
        .resizable(false)
        .exact_size(36.0)
        .frame(frame)
        .show(ui, |ui| {
            egui::ScrollArea::horizontal()
                .id_salt("desktop_mode_strip_scroll")
                .show(ui, |ui| {
                    ui.horizontal_centered(|ui| {
                        ui.spacing_mut().item_spacing.x = space::XS;
                        match app.mode {
                            Mode::Edit => edit_strip(app, ui),
                            Mode::Sculpt => sculpt_strip(app, ui),
                            Mode::Paint => paint_strip(app, ui),
                            Mode::Draw => crate::pencil_tool::strip(app, ui),
                            Mode::Pose => pose_strip(app, ui),
                            Mode::Object => {}
                        }
                    });
                });
        });

    let rect = resp.response.rect;
    let y = rect.top() + 0.5;
    ui.painter().line_segment(
        [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
        Stroke::new(1.0, t.hairline),
    );
}

fn edit_strip(app: &mut App, ui: &mut egui::Ui) {
    if app.rig_ui.painting {
        crate::ui_rig::weight_mode_strip(app, ui);
        return;
    }
    let h = space::ROW_DESKTOP;
    if app.active_armature_id().is_some() {
        for (a, ic, lbl) in [
            (Act::AddBone, Icon::Plus, "Add Bone"),
            (Act::ExtrudeBone, Icon::Extrude, "Extrude"),
            (Act::ParentBone, Icon::Constraints, "Parent"),
            (Act::Delete, Icon::Trash, "Delete"),
        ] {
            let en = a.enabled(app);
            let r = ui.add_enabled_ui(en, |ui| {
                icon_button(ui, Some(ic), tr(lbl), false, Vec2::new(0.0, h))
            });
            if en && r.inner.clicked() {
                a.run(app, ui.ctx());
            }
        }
        return;
    }

    // Single connected [Vertex | Edge | Face] segmented selector (replaces floating double-boxed widget)
    let mut sel_idx = match app.sel_mode {
        EditSelMode::Vertex => 0,
        EditSelMode::Edge => 1,
        EditSelMode::Face => 2,
    };
    let sel_labels = [tr("Vertex"), tr("Edge"), tr("Face")];
    if segmented_bar(ui, "desktop_edit_sel_mode", &sel_labels, &mut sel_idx, 24.0) {
        let next = match sel_idx {
            0 => EditSelMode::Vertex,
            1 => EditSelMode::Edge,
            _ => EditSelMode::Face,
        };
        app.set_edit_sel_mode(next);
    }

    hairline_vsep(ui, 20.0);

    for (a, ic, lbl, active) in [
        (Act::Extrude, Icon::Extrude, "Extrude", false),
        (Act::Inset, Icon::Inset, "Inset", false),
        (Act::Bevel, Icon::Bevel, "Bevel", false),
        (Act::LoopCut, Icon::LoopCut, "Loop Cut", false),
        (Act::Knife, Icon::Knife, "Knife", app.knife_active),
        (Act::Subdivide, Icon::Subdivide, "Subdivide", false),
    ] {
        let en = a.enabled(app);
        let r = ui.add_enabled_ui(en, |ui| {
            icon_button(ui, Some(ic), tr(lbl), active, Vec2::new(0.0, h))
        });
        if en && r.inner.on_hover_text(tr(a.label())).clicked() {
            a.run(app, ui.ctx());
        }
    }

    hairline_vsep(ui, 20.0);

    let more = dropdown_button(ui, Some(Icon::More), tr("More"), app.mt.prop_on, false, Vec2::new(0.0, h));
    egui::Popup::menu(&more).show(|ui| {
        ui.set_min_width(228.0);
        egui::ScrollArea::vertical()
            .max_height(340.0)
            .show(ui, |ui| {
                crate::mesh_tools::proportional_controls(app, ui);
                menu_act_rows(ui, app, EDIT_MORE_ACTS);
            });
    });
}

fn sculpt_strip(app: &mut App, ui: &mut egui::Ui) {
    let h = space::ROW_DESKTOP;

    // Desktop Left Tool Rail already holds the 6 primary brushes + X mirror.
    // Keep the bottom strip focused on non-duplicated Sculpt controls.
    if icon_button(ui, None, tr("Carve"), app.sculpt.invert, Vec2::new(0.0, h))
        .on_hover_text(tr("Invert brush stroke to carve inward (same as holding Shift)"))
        .clicked()
    {
        app.sculpt.invert = !app.sculpt.invert;
    }

    let extra_active = EXTRA_SCULPT_BRUSHES.contains(&app.sculpt.brush);
    let more = dropdown_button(
        ui,
        Some(Icon::More),
        tr("More Brushes"),
        extra_active,
        false,
        Vec2::new(0.0, h),
    );
    egui::Popup::menu(&more).show(|ui| {
        ui.set_min_width(188.0);
        for brush in EXTRA_SCULPT_BRUSHES {
            if menu_row(
                ui,
                Some(sculpt_brush_icon(brush)),
                tr(brush.name()),
                "",
                app.sculpt.brush == brush,
                true,
            )
            .on_hover_text(tr(brush.tip()))
            .clicked()
            {
                crate::sculpt_tool::brush_action(brush).run(app, ui.ctx());
                ui.close();
            }
        }
    });

    hairline_vsep(ui, 20.0);

    // Y / Z symmetry toggles (X is on the left tool rail)
    if icon_button(ui, None, "Y", app.sculpt.mirror_y, Vec2::new(28.0, h))
        .on_hover_text(tr("Mirror Y"))
        .clicked()
    {
        app.sculpt.mirror_y = !app.sculpt.mirror_y;
    }
    if icon_button(ui, None, "Z", app.sculpt.mirror_z, Vec2::new(28.0, h))
        .on_hover_text(tr("Mirror Z"))
        .clicked()
    {
        app.sculpt.mirror_z = !app.sculpt.mirror_z;
    }

    hairline_vsep(ui, 20.0);

    let settings = dropdown_button(
        ui,
        Some(Icon::Settings),
        tr("Sculpt Settings"),
        false,
        false,
        Vec2::new(0.0, h),
    );
    egui::Popup::menu(&settings).show(|ui| {
        ui.set_width(248.0);
        egui::ScrollArea::vertical()
            .max_height(340.0)
            .show(ui, |ui| crate::sculpt_tool::toolbar(app, ui));
    });
}

fn paint_strip(app: &mut App, ui: &mut egui::Ui) {
    let h = space::ROW_DESKTOP;
    let mut tgt = usize::from(app.paint.target == PaintTarget::Vertex);
    let tgt_labels = [tr("Texture"), tr("Vertex Colors")];
    if segmented_bar(ui, "desktop_paint_target", &tgt_labels, &mut tgt, 24.0) {
        let next = if tgt == 1 {
            PaintTarget::Vertex
        } else {
            PaintTarget::Texture
        };
        if app.paint.target != next {
            crate::paint_tool::flush(app);
            app.paint.target = next;
            app.paint.stroke = None;
            if next == PaintTarget::Texture {
                app.shading = crate::render::Shading::Material;
            }
        }
    }

    hairline_vsep(ui, 20.0);

    for brush in PaintBrush::ALL {
        let active = app.paint.brush == brush;
        if icon_button(
            ui,
            Some(paint_brush_icon(brush)),
            tr(brush.name()),
            active,
            Vec2::new(0.0, h),
        )
        .on_hover_text(tr(brush.tip()))
        .clicked()
        {
            app.paint.brush = brush;
        }
    }

    hairline_vsep(ui, 20.0);

    let col_btn = paint_color_button(ui, &mut app.paint.color, Vec2::new(32.0, h))
        .on_hover_text(tr("Brush color"));
    egui::Popup::menu(&col_btn).show(|ui| {
        ui.color_edit_button_rgba_unmultiplied(&mut app.paint.color);
    });

    if icon_button(ui, Some(Icon::Uv), tr("UV Editor"), app.uv_open, Vec2::new(0.0, h)).clicked() {
        Act::UvEditor.run(app, ui.ctx());
    }

    let settings = dropdown_button(
        ui,
        Some(Icon::Settings),
        tr("Paint"),
        false,
        false,
        Vec2::new(0.0, h),
    );
    egui::Popup::menu(&settings).show(|ui| {
        ui.set_width(248.0);
        egui::ScrollArea::vertical()
            .max_height(340.0)
            .show(ui, |ui| crate::paint_tool::toolbar(app, ui));
    });
}

fn pose_strip(app: &mut App, ui: &mut egui::Ui) {
    let h = space::ROW_DESKTOP;
    for (a, ic, lbl) in [
        (Act::InsertKey, Icon::Diamond, "Key"),
        (Act::CopyPose, Icon::Duplicate, "Copy Pose"),
        (Act::PastePose, Icon::Sheet, "Paste Pose"),
        (Act::PastePoseMirrored, Icon::ArrowRight, "Paste Mirrored"),
        (Act::ResetPose, Icon::Reset, "Reset Pose"),
    ] {
        let en = a.enabled(app);
        let r = ui.add_enabled_ui(en, |ui| {
            icon_button(ui, Some(ic), tr(lbl), false, Vec2::new(0.0, h))
        });
        if en && r.inner.on_hover_text(tr(a.label())).clicked() {
            a.run(app, ui.ctx());
        }
    }
    hairline_vsep(ui, 20.0);
    for (a, ic, lbl) in [
        (Act::AddIk, Icon::Rig, "Add IK"),
        (Act::PaintWeights, Icon::Brush, "Weight Paint"),
    ] {
        let en = a.enabled(app);
        let r = ui.add_enabled_ui(en, |ui| {
            icon_button(ui, Some(ic), tr(lbl), a == Act::PaintWeights && app.rig_ui.painting, Vec2::new(0.0, h))
        });
        if en && r.inner.on_hover_text(tr(a.label())).clicked() {
            a.run(app, ui.ctx());
        }
    }
    let more = dropdown_button(ui, Some(Icon::More), tr("More"), false, false, Vec2::new(0.0, h));
    egui::Popup::menu(&more).show(|ui| {
        ui.set_min_width(200.0);
        menu_act_rows(ui, app, &[Act::DeleteKey, Act::ClearLocation, Act::ClearRotation, Act::ClearScale]);
    });
}
