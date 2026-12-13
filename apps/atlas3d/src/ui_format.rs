//! Camera format, platform presets, frame guides and render memory warning.

use crate::app::App;
use atlas_core::cam_format::{self as cf, AspectPreset, CameraFormat, Platform, SensorFit};
use atlas_core::i18n::tr;
use atlas_core::scene::{ObjId, ObjKind};
use eframe::egui::{self, RichText};

/// Chip height: comfortable for a finger as well as a mouse.
const CHIP: f32 = 30.0;

fn chip(ui: &mut egui::Ui, on: bool, text: &str) -> egui::Response {
    ui.add(egui::Button::selectable(on, text).min_size(egui::vec2(0.0, CHIP)))
}

/// Aspect chips, size boxes and sensor fit. True when `f` changed.
pub fn edit_format(ui: &mut egui::Ui, f: &mut CameraFormat) -> bool {
    let before = *f;
    ui.horizontal_wrapped(|ui| {
        for p in AspectPreset::ALL {
            let label = if p == AspectPreset::Custom { tr("Custom").to_string() } else { p.label().to_string() };
            if chip(ui, f.preset == p, &label).clicked() {
                if p == AspectPreset::Custom {
                    f.preset = p;
                } else {
                    f.set_preset(p);
                }
            }
        }
    });
    let (mut w, mut h) = (f.width, f.height);
    ui.horizontal(|ui| {
        ui.add(egui::DragValue::new(&mut w).update_while_editing(false).range(cf::MIN_SIDE..=cf::MAX_SIDE).suffix(" px"));
        ui.label("×");
        ui.add(egui::DragValue::new(&mut h).update_while_editing(false).range(cf::MIN_SIDE..=cf::MAX_SIDE).suffix(" px"));
    });
    if (w, h) != (f.width, f.height) {
        // A ratio preset stays locked to its ratio: editing one side moves the other.
        match f.preset.ratio() {
            Some((a, b)) if w != f.width => h = (w as u64 * b as u64 / a as u64) as u32,
            Some((a, b)) => w = (h as u64 * a as u64 / b as u64) as u32,
            None => {}
        }
        let keep = f.preset;
        f.set_size(w, h);
        if keep != AspectPreset::Custom && f.preset != keep {
            f.preset = AspectPreset::Custom;
        }
    }
    ui.horizontal(|ui| {
        ui.label(tr("Field of view spans"));
        egui::ComboBox::from_id_salt("sensor_fit").selected_text(tr(f.sensor_fit.label())).show_ui(ui, |ui| {
            for s in SensorFit::ALL {
                ui.selectable_value(&mut f.sensor_fit, s, tr(s.label()));
            }
        });
    })
    .response
    .on_hover_text(tr("Auto: the longer side. Width or Height: always that side."));
    *f != before
}

/// Set the size of the camera that renders (its own format, or the scene
/// default when it has none), the frame rate and the codec.
fn apply_platform(app: &mut App, p: &Platform) {
    let target = app.scene.active_camera;
    let own = target.is_some_and(|id| matches!(app.scene.get(id).map(|o| &o.kind), Some(ObjKind::Camera(c)) if c.format.is_some()));
    if own {
        let id = target.unwrap();
        let mut f = app.scene.camera_format(id);
        f.set_size(p.width, p.height);
        if let Some(ObjKind::Camera(c)) = app.scene.get_mut(id).map(|o| &mut o.kind) {
            c.format = Some(f);
        }
    } else {
        app.scene.render.width = p.width;
        app.scene.render.height = p.height;
    }
    app.scene.fps = p.fps;
    app.scene.render.codec = p.codec;
    app.label("Platform Preset");
}

fn platform_chips(app: &mut App, ui: &mut egui::Ui) {
    let (w, h) = app.scene.render_size();
    let fps = app.scene.fps;
    ui.label(tr("Platform"));
    ui.horizontal_wrapped(|ui| {
        for p in cf::PLATFORMS {
            let on = p.width == w && p.height == h && p.fps == fps;
            if chip(ui, on, tr(p.name)).on_hover_text(format!("{}×{} · {} fps · {}", p.width, p.height, p.fps, p.codec.label())).clicked() {
                apply_platform(app, &p);
            }
        }
    });
    ui.label(RichText::new(format!("{} {}", tr("Values reviewed on"), cf::PLATFORMS_REVIEWED)).weak().small());
}

/// Camera properties: own format or inherit the scene's.
pub fn camera_format_props(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    let Some(ObjKind::Camera(c)) = app.scene.get(id).map(|o| &o.kind) else { return };
    let mut own = c.format.is_some();
    ui.separator();
    ui.label(RichText::new(tr("Format")).strong());
    let was_own = own;
    ui.checkbox(&mut own, tr("Own format")).on_hover_text(tr("Off: this camera uses the size of the Render tab"));
    let mut f = app.scene.camera_format(id);
    let mut changed = own != was_own;
    if own {
        changed |= edit_format(ui, &mut f);
    } else {
        ui.label(RichText::new(format!("{}×{} ({})", f.width, f.height, tr("from the scene"))).weak());
    }
    if changed {
        if let Some(ObjKind::Camera(c)) = app.scene.get_mut(id).map(|o| &mut o.kind) {
            c.format = own.then_some(f);
        }
        app.label("Camera Format");
    }
    if own {
        platform_chips(app, ui);
    }
}

/// Active render camera chooser (shown only when scene has >1 camera).
pub fn render_camera_picker(app: &mut App, ui: &mut egui::Ui) {
    let cams: Vec<(ObjId, String)> = app
        .scene
        .objects
        .iter()
        .filter(|o| matches!(o.kind, ObjKind::Camera(_)))
        .map(|o| (o.id, o.name.clone()))
        .collect();
    if cams.len() > 1 {
        let cur = app.scene.active_camera;
        ui.horizontal(|ui| {
            ui.label(tr("Render from"));
            let name = cams.iter().find(|(i, _)| Some(*i) == cur).map(|(_, n)| n.clone()).unwrap_or_default();
            egui::ComboBox::from_id_salt("render_cam").selected_text(name).show_ui(ui, |ui| {
                for (id, n) in &cams {
                    if ui.selectable_label(Some(*id) == cur, n).clicked() && Some(*id) != cur {
                        app.scene.active_camera = Some(*id);
                        app.label("Render Camera");
                    }
                }
            });
        });
    }
}

/// Advanced tab: Platform presets, camera frame guides, and memory estimate.
pub fn render_guides_and_memory(app: &mut App, ui: &mut egui::Ui) {
    platform_chips(app, ui);
    ui.add_space(4.0);

    let g = app.scene.frame_guides;
    let mut g2 = g;
    ui.label(tr("Frame in camera view"));
    ui.add(egui::Slider::new(&mut g2.mask, 0.0..=1.0).text(tr("Outside mask")));
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut g2.thirds, tr("Thirds guides"));
        ui.checkbox(&mut g2.safe, tr("Safe zone"));
    });
    if g2 != g {
        app.scene.frame_guides = g2;
        app.label("Frame Guides");
    }

    let (w, h) = app.scene.render_size();
    let need = cf::memory_estimate(w, h, app.scene.render.samples);
    let mut text = format!("{} ~ {}", tr("Memory needed"), cf::human_bytes(need));
    let mut warn = false;
    if let Some(avail) = cf::available_memory() {
        text += &format!(" ({} {})", cf::human_bytes(avail), tr("free"));
        warn = need > avail / 10 * 8;
    }
    if warn {
        ui.colored_label(egui::Color32::from_rgb(240, 160, 60), format!("! {text}"));
        ui.label(RichText::new(tr("This may not fit in memory: lower the size or the smooth edges.")).small());
    } else {
        ui.label(RichText::new(text).weak());
    }
}

/// Render tab: size of the camera that renders, platform presets, camera
/// chooser, frame guides and the memory estimate.
#[allow(dead_code)]
pub fn render_format_props(app: &mut App, ui: &mut egui::Ui) {
    render_camera_picker(app, ui);
    let own = app.scene.active_camera.filter(|&id| matches!(app.scene.get(id).map(|o| &o.kind), Some(ObjKind::Camera(c)) if c.format.is_some()));
    ui.label(tr("Size"));
    if let Some(id) = own {
        ui.label(RichText::new(tr("This camera has its own format (Camera tab).")).weak());
        let mut f = app.scene.camera_format(id);
        if edit_format(ui, &mut f) {
            if let Some(ObjKind::Camera(c)) = app.scene.get_mut(id).map(|o| &mut o.kind) {
                c.format = Some(f);
            }
            app.label("Camera Format");
        }
    } else {
        let mut f = CameraFormat::new(app.scene.render.width, app.scene.render.height, SensorFit::Auto);
        if edit_format(ui, &mut f) {
            app.scene.render.width = f.width;
            app.scene.render.height = f.height;
            app.label("Render Settings");
        }
    }
    render_guides_and_memory(app, ui);
}
