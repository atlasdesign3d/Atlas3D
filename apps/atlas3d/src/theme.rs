//! Logo-inspired violet on charcoal, with larger targets in touch mode.

use crate::app::Prefs;
use eframe::egui::{self, Color32, CornerRadius, Stroke};

pub const ACCENT: Color32 = Color32::from_rgb(169, 91, 232);

pub fn apply(ctx: &egui::Context, prefs: &Prefs) {
    let zoom = prefs.ui_scale.clamp(0.5, 3.0);
    if (ctx.zoom_factor() - zoom).abs() > 1e-3 {
        ctx.set_zoom_factor(zoom);
    }
    let mut v = if prefs.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    let accent = if prefs.dark { ACCENT } else { Color32::from_rgb(112, 43, 171) };
    if prefs.dark {
        v.panel_fill = Color32::from_rgb(29, 25, 34);
        v.window_fill = Color32::from_rgb(24, 21, 29);
        v.extreme_bg_color = Color32::from_rgb(16, 14, 20);
        v.faint_bg_color = Color32::from_gray(54);
        v.widgets.noninteractive.bg_fill = Color32::from_gray(48);
        v.widgets.inactive.bg_fill = Color32::from_gray(70);
        v.widgets.inactive.weak_bg_fill = Color32::from_gray(62);
        v.widgets.hovered.bg_fill = Color32::from_gray(88);
        v.widgets.hovered.weak_bg_fill = Color32::from_gray(80);
        v.widgets.inactive.fg_stroke = Stroke::new(1.0, Color32::from_gray(225));
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, Color32::from_gray(215));
    }
    v.selection.bg_fill = accent;
    v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    v.widgets.active.bg_fill = accent;
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.noninteractive] {
        w.corner_radius = CornerRadius::same(4);
    }
    v.window_corner_radius = CornerRadius::same(8);
    ctx.set_visuals(v);
    ctx.all_styles_mut(|s| {
        let touch = prefs.touch;
        s.spacing.item_spacing = if touch { egui::vec2(10.0, 8.0) } else { egui::vec2(6.0, 4.0) };
        s.spacing.button_padding = if touch { egui::vec2(10.0, 7.0) } else { egui::vec2(6.0, 3.0) };
        s.spacing.interact_size.y = if touch { 48.0 } else { 22.0 };
        s.spacing.slider_width = 130.0;
        s.interaction.tooltip_delay = 0.35;
    });
}

/// Add the bundled icon fonts after egui's own fonts (as fallbacks).
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    for (name, data) in [
        ("atlas-dejavu", &include_bytes!("../assets/symbols-dejavu.ttf")[..]),
        ("atlas-noto", &include_bytes!("../assets/symbols-noto.ttf")[..]),
    ] {
        fonts.font_data.insert(name.into(), std::sync::Arc::new(egui::FontData::from_static(data)));
        for fam in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            fonts.families.entry(fam).or_default().push(name.into());
        }
    }
    ctx.set_fonts(fonts);
}
