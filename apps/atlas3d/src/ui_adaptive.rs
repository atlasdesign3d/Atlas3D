//! Shared contents for a docked inspector or a compact bottom sheet.
use crate::{app::App, panels, tr};
use eframe::egui;

/// Returns the selected tab, or zero after closing the sheet.
pub(crate) fn inspector(app: &mut App, ui: &mut egui::Ui, selected: u8, closable: bool) -> u8 {
    let size = ui.ctx().content_rect().size();
    if !closable && atlas_core::touch::LayoutClass::classify(size.x, size.y, app.prefs.touch) == atlas_core::touch::LayoutClass::Wide {
        egui::Panel::top("adaptive_objects").resizable(true).default_size(size.y * 0.35).size_range(96.0..=size.y * 0.6).show(ui, |ui| {
            ui.label(tr("Scene Objects"));
            egui::ScrollArea::vertical().id_salt("adaptive_objects_scroll").show(ui, |ui| panels::outliner(app, ui));
        });
        egui::ScrollArea::vertical().id_salt("adaptive_properties_scroll").show(ui, |ui| panels::properties(app, ui));
        return selected;
    }
    let mut tab = if selected == 2 { 2 } else { 1 };
    ui.horizontal_wrapped(|ui| {
        for (value, name) in [(1, "Scene Objects"), (2, "Properties")] {
            if ui.selectable_label(tab == value, tr(name)).clicked() {
                tab = value;
            }
        }
        if closable && ui.add(egui::Button::new("✕").min_size(egui::vec2(44.0, 44.0))).on_hover_text(tr("Close")).clicked() {
            tab = 0;
        }
    });
    ui.separator();
    egui::ScrollArea::vertical().id_salt("adaptive_inspector_scroll").auto_shrink([false, false]).show(ui, |ui| {
        if tab == 2 { panels::properties(app, ui); }
        else { panels::outliner(app, ui); }
    });
    tab
}
