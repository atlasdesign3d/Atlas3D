//! "Real camera" rows of the Look (Render properties): motion blur, bokeh,
//! lens glare, cavity / edges. The effects themselves are in
//! `atlas_core::lens` (data + math) and `postfx.rs` (GPU passes).

use crate::tr;
use atlas_core::look::{Look, Quality};
use eframe::egui::{self, RichText};

/// Icon of the section.
pub const ICON: &str = "📷";

fn slider(ui: &mut egui::Ui, label: &str, v: &mut f32, r: std::ops::RangeInclusive<f32>) {
    ui.label(tr(label));
    ui.add(egui::Slider::new(v, r));
    ui.end_row();
}

fn effect(ui: &mut egui::Ui, on: &mut bool, name: &str, tip: &str, body: impl FnOnce(&mut egui::Ui)) {
    ui.checkbox(on, RichText::new(tr(name)).strong()).on_hover_text(tr(tip));
    if *on {
        ui.indent(name, |ui| {
            egui::Grid::new(("lens", name)).num_columns(2).spacing([8.0, 4.0]).show(ui, body);
        });
    }
}

/// The contrast look and white balance rows of the Color grid.
pub fn color_rows(ui: &mut egui::Ui, l: &mut Look) {
    if matches!(l.tonemap, atlas_core::look::Tonemap::AgX | atlas_core::look::Tonemap::Filmic) {
        ui.label(tr("Contrast look"));
        egui::ComboBox::from_id_salt("tone_look").selected_text(tr(l.tone_look.name())).show_ui(ui, |ui| {
            for t in atlas_core::lens::ToneLook::ALL {
                ui.selectable_value(&mut l.tone_look, t, tr(t.name()));
            }
        });
        ui.end_row();
    }
    ui.label(tr("Temperature"));
    ui.add(egui::Slider::new(&mut l.temperature, 2000.0..=12000.0).suffix(" K")).on_hover_text(tr("White balance: 6500 K is neutral, higher is warmer"));
    ui.end_row();
}

/// The "Real camera" section. `quality` is this device's viewport quality.
pub fn section(ui: &mut egui::Ui, l: &mut Look, quality: Quality) {
    let lens = &mut l.lens;
    let open = lens.any();
    let shown = egui::CollapsingHeader::new(RichText::new(format!("{ICON} {}", tr("Real camera"))).strong()).default_open(open).show(ui, |ui| {
        effect(ui, &mut lens.motion_blur, "Motion blur", "Streaks from camera and object movement (while playing, in camera view and in renders)", |ui| {
            slider(ui, "Shutter angle", &mut lens.shutter_deg, 0.0..=360.0);
        });
        effect(ui, &mut lens.bokeh, "Realistic bokeh", "Blur shaped like the lens aperture (needs Depth of field on the camera)", |ui| {
            ui.label(tr("Blades"));
            let mut n = lens.blades as i32;
            ui.add(egui::Slider::new(&mut n, 0..=12)).on_hover_text(tr("0 = round"));
            lens.blades = n.max(0) as u32;
            ui.end_row();
            slider(ui, "Rotation", &mut lens.bokeh_rotation, 0.0..=360.0);
            slider(ui, "Cat-eye", &mut lens.cat_eye, 0.0..=1.0);
            slider(ui, "Lens fringes", &mut lens.aberration, 0.0..=1.0);
            slider(ui, "Bright discs", &mut lens.highlights, 0.0..=4.0);
        });
        effect(ui, &mut lens.glare, "Lens glare", "Stars, ghosts and haze over very bright lights", |ui| {
            slider(ui, "Threshold", &mut lens.glare_threshold, 0.5..=20.0);
            slider(ui, "Intensity", &mut lens.glare_intensity, 0.0..=2.0);
            ui.label(tr("Star spikes"));
            ui.horizontal(|ui| {
                ui.checkbox(&mut lens.star, "");
                for n in [4u32, 6, 8] {
                    ui.selectable_value(&mut lens.star_points, n, n.to_string());
                }
            });
            ui.end_row();
            slider(ui, "Spike length", &mut lens.star_length, 0.02..=0.4);
            ui.label(tr("Ghosts"));
            ui.add(egui::Slider::new(&mut lens.ghost_strength, 0.0..=2.0));
            ui.end_row();
            ui.label(tr("Haze"));
            ui.add(egui::Slider::new(&mut lens.haze_strength, 0.0..=2.0));
            ui.end_row();
        });
        effect(ui, &mut lens.cavity, "Cavity and edges", "Darken creases and brighten edges for more detail", |ui| {
            slider(ui, "Cavities", &mut lens.cavity_strength, 0.0..=1.5);
            slider(ui, "Edges", &mut lens.edge_strength, 0.0..=1.5);
            slider(ui, "Size", &mut lens.cavity_radius, 0.5..=8.0);
        });
        if quality == Quality::Low && lens.any() {
            ui.label(RichText::new(tr("Heavy effects are off in Low quality (this device).")).weak());
        }
    });
    // Developer screenshots (ATLAS_SETUP=realcam) scroll to this section.
    if cfg!(debug_assertions) && std::env::var("ATLAS_SETUP").is_ok_and(|v| v.contains("realcam")) {
        shown.header_response.scroll_to_me(Some(egui::Align::TOP));
    }
}
