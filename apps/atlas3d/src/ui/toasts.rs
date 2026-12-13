//! Non-blocking single-slot TOP_CENTER toast anchored below the header bar.
//! Latest toast replaces stale messages so toasts never stack over sheets or the 3D subject.

use crate::app::App;
use crate::ui::primitives::popup_frame;
use crate::ui::tokens::{self, radius, space, type_scale};
use eframe::egui::{self, Align2, Margin, RichText, Vec2};

/// Render at most one active toast at `TOP_CENTER` below the top header / corners.
pub fn show(app: &App, ctx: &egui::Context) {
    let Some((msg, _)) = app.toasts.last() else {
        return;
    };
    let t = tokens::ctx(ctx);
    let top_y = ctx
        .data(|d| d.get_temp::<f32>(egui::Id::unique("atlas_toast_top")))
        .unwrap_or(space::HEADER_DESKTOP + space::SM);
    let max_w = (ctx.content_rect().width() - 32.0).clamp(160.0, 420.0);

    // Preferences covers the whole screen height: a toast would hide its
    // title or its Close button, so it waits until the window closes.
    if app.ui_state.prefs_open {
        return;
    }
    // On the start screen the top holds the logo and title: toasts go below.
    let home = app.ui_state.welcome || app.ui_state.home_open;
    let (align, off) = if home { (Align2::CENTER_BOTTOM, Vec2::new(0.0, -space::LG)) } else { (Align2::CENTER_TOP, Vec2::new(0.0, top_y)) };
    egui::Area::new(egui::Id::unique("atlas_toast_area"))
        .anchor(align, off)
        .order(egui::Order::Tooltip)
        .interactable(false)
        .show(ctx, |ui| {
            popup_frame(&t, radius::CARD, Margin::symmetric(12, 6)).show(ui, |ui| {
                ui.set_max_width(max_w);
                ui.add(
                    egui::Label::new(
                        RichText::new(msg)
                            .size(type_scale::BODY)
                            .color(t.ink_primary),
                    )
                    .truncate(),
                );
            });
        });
}
