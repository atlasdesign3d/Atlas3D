//! Slim 48px Desktop Left Tool Rail: borderless ghost 36x36px icon slots with
//! 2px left lavender active indicator bar, fitting cleanly inside 720px height.

use crate::actions::Act;
use crate::app::{App, Mode, Tool};
use crate::panels;
use crate::tr;
use crate::ui::icons::Icon;
use crate::ui::mode_strip::{sculpt_brush_icon, PRIMARY_SCULPT_BRUSHES};
use crate::ui::primitives::{hairline_sep, icon_button, tool_rail_button};
use crate::ui::tokens::{self, space};
use eframe::egui::{self, Margin, Pos2, Stroke, Vec2};

/// Render the docked 48px Desktop Left Tool Rail.
pub fn show_desktop(app: &mut App, ui: &mut egui::Ui) {
    let t = tokens::of(ui);
    let frame = egui::Frame::NONE
        .fill(t.bg_panel)
        .inner_margin(Margin::symmetric(6, space::SM as i8));

    let resp = egui::Panel::left("atlas_desktop_tool_rail")
        .resizable(false)
        .exact_size(space::RAIL_DESKTOP)
        .frame(frame)
        .show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.spacing_mut().item_spacing.y = space::XS;
                let slot = Vec2::splat(36.0);

                if app.mode == Mode::Sculpt {
                    // Contextual live Sculpt brush rail + X symmetry toggle
                    for brush in PRIMARY_SCULPT_BRUSHES {
                        let active = app.sculpt.brush == brush;
                        if tool_rail_button(ui, sculpt_brush_icon(brush), active, slot)
                            .on_hover_text(tr(brush.tip()))
                            .clicked()
                        {
                            crate::sculpt_tool::brush_action(brush).run(app, ui.ctx());
                        }
                    }

                    hairline_sep(ui);

                    if icon_button(ui, None, "X", app.sculpt.mirror_x, slot)
                        .on_hover_text(tr("Mirror X"))
                        .clicked()
                    {
                        app.sculpt.mirror_x = !app.sculpt.mirror_x;
                    }

                    hairline_sep(ui);

                    if tool_rail_button(ui, Icon::Focus, false, slot)
                        .on_hover_text(tr("Frame Selected"))
                        .clicked()
                    {
                        Act::FrameSelected.run(app, ui.ctx());
                    }
                } else {
                    let transform_active = app.mode != Mode::Paint;

                    for (tool, icon, label) in [
                        (Tool::Select, Icon::Select, "Select"),
                        (Tool::Move, Icon::Move, "Move"),
                        (Tool::Rotate, Icon::Rotate, "Rotate"),
                        (Tool::Scale, Icon::Scale, "Scale"),
                    ] {
                        if tool_rail_button(ui, icon, transform_active && app.tool == tool, slot)
                            .on_hover_text(tr(label))
                            .clicked()
                        {
                            app.tool = tool;
                        }
                    }

                    hairline_sep(ui);

                    let add = tool_rail_button(ui, Icon::Plus, app.place_on_tap, slot)
                        .on_hover_text(tr("Add"));
                    egui::Popup::menu(&add).show(|ui| {
                        panels::add_menu_items(ui, app);
                    });

                    hairline_sep(ui);

                    if tool_rail_button(ui, Icon::Snap, app.snap, slot)
                        .on_hover_text(tr("Snap"))
                        .clicked()
                    {
                        app.toggle_snap();
                    }

                    if tool_rail_button(ui, Icon::Focus, false, slot)
                        .on_hover_text(tr("Frame Selected"))
                        .clicked()
                    {
                        Act::FrameSelected.run(app, ui.ctx());
                    }
                }
            });
        });

    let rect = resp.response.rect;
    let x = rect.right() - 0.5;
    ui.painter().line_segment(
        [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
        Stroke::new(1.0, t.hairline),
    );
}
