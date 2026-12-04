//! Properties panels for generated objects (Data tab): curves and 3D text.
//! Curves are edited here (shape settings) and in Edit Mode (control
//! points with the move gizmo or G); text is edited fully here.

use crate::actions::Act;
use crate::app::{App, Mode};
use crate::panels::act_button;
use crate::tr;
use atlas_core::curve::{CurveData, CurveKind};
use atlas_core::scene::ObjId;
use atlas_core::text3d::{missing_glyphs, TextData};
use eframe::egui::{self, RichText};

pub fn curve_props(app: &mut App, ui: &mut egui::Ui, id: ObjId, data: &CurveData) {
    let mut c2 = data.clone();
    ui.heading(tr("Curve"));
    let edit_hint = if crate::ui::shell::is_touch_ui(ui.ctx()) {
        tr("Edit the points in Edit Mode: select them and move with the gizmo.")
    } else {
        tr("Edit the points in Edit Mode (Tab): select them and move with the gizmo or G.")
    };
    ui.label(RichText::new(edit_hint).weak());
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(tr("Type"));
        ui.selectable_value(&mut c2.kind, CurveKind::Bezier, tr("Bezier"));
        ui.selectable_value(&mut c2.kind, CurveKind::Poly, tr("Straight"));
    });
    egui::Grid::new("curve").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
        ui.label(tr("Radius"));
        ui.add(egui::Slider::new(&mut c2.radius, 0.002..=0.5).logarithmic(true).suffix(" m"));
        ui.end_row();
        ui.label(tr("Sides"));
        ui.add(egui::Slider::new(&mut c2.sides, 3..=32));
        ui.end_row();
        ui.label(tr("Resolution")).on_hover_text(tr("Segments between points"));
        ui.add(egui::Slider::new(&mut c2.resolution, 1..=32));
        ui.end_row();
        ui.label(tr("Closed")).on_hover_text(tr("Loop back to the first point"));
        ui.checkbox(&mut c2.closed, "");
        ui.end_row();
        ui.label(tr("Taper ends")).on_hover_text(tr("Thin ends, like a tail"));
        ui.add_enabled(!c2.closed, egui::Checkbox::new(&mut c2.taper, ""));
        ui.end_row();
    });
    if c2 != *data {
        if let Some(t) = app.scene.get_mut(id) {
            t.kind = atlas_core::scene::ObjKind::Curve(c2);
        }
        app.label("Curve");
    }
    ui.add_space(6.0);
    ui.label(format!("{} ({})", tr("Points"), data.points.len()));
    ui.horizontal_wrapped(|ui| {
        for i in 0..data.points.len() {
            let sel = app.mode == Mode::Edit && app.edit_sel.contains(&(i as u32));
            if ui.selectable_label(sel, format!("{}", i + 1)).on_hover_text(tr("Edit this point")).clicked() {
                if app.mode != Mode::Edit {
                    app.toggle_edit();
                }
                app.edit_sel = [i as u32].into_iter().collect();
            }
        }
    });
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        act_button(ui, app, Act::CurveAddPoint, false);
        act_button(ui, app, Act::CurveRemovePoint, false);
    });
    ui.add_space(4.0);
    act_button(ui, app, Act::ConvertToMesh, false);
}

pub fn text_props(app: &mut App, ui: &mut egui::Ui, id: ObjId, data: &TextData) {
    let mut t2 = data.clone();
    ui.heading(tr("Text"));
    ui.label(RichText::new(tr("The text faces the front view; change what it says here.")).weak());
    ui.add_space(4.0);
    ui.add(egui::TextEdit::multiline(&mut t2.text).desired_rows(3).desired_width(f32::INFINITY).hint_text(tr("Type here…")));
    egui::Grid::new("text").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
        ui.label(tr("Size"));
        ui.add(egui::Slider::new(&mut t2.size, 0.05..=10.0).logarithmic(true).suffix(" m"));
        ui.end_row();
        ui.label(tr("Depth"));
        ui.add(egui::Slider::new(&mut t2.depth, 0.0..=2.0).suffix(" m"));
        ui.end_row();
    });
    if t2 != *data {
        if let Some(t) = app.scene.get_mut(id) {
            t.kind = atlas_core::scene::ObjKind::Text(t2.clone());
        }
        app.label("Text");
    }
    let missing = missing_glyphs(&t2.text);
    if !missing.is_empty() {
        let shown: String = missing.iter().take(12).collect();
        ui.label(RichText::new(format!("{} {shown}", tr("Characters not in the font"))).weak());
    }
    if let Some((m, _)) = app.eval(id) {
        ui.label(RichText::new(format!("{}: {}", tr("Triangles"), m.tri_count())).weak());
    }
    ui.add_space(4.0);
    act_button(ui, app, Act::ConvertToMesh, false);
}
