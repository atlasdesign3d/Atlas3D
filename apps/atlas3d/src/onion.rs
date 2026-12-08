//! Onion skinning in the viewport: translucent ghosts of the animated
//! objects on earlier (warm) and later (cool) frames. Ghosts reuse the
//! renderer's flat tint pass, so nothing in the scene changes.

use crate::app::App;
use crate::render::RenderMesh;
use crate::tr;
use atlas_core::glam::Mat4;
use atlas_core::onion;
use atlas_core::scene::{ObjId, ObjKind};
use eframe::egui;
use std::sync::Arc;

/// Most ghosts drawn per frame, so a big selection stays light.
const MAX_GHOSTS: usize = 64;

/// Ghost meshes for this viewport frame: (mesh, world matrix, tint).
pub fn ghosts(app: &mut App) -> Vec<(Arc<RenderMesh>, Mat4, [f32; 4])> {
    let s = app.prefs.onion.clone();
    if !s.enabled {
        return Vec::new();
    }
    let ids: Vec<ObjId> = app
        .scene
        .objects
        .iter()
        .filter(|o| o.visible && matches!(o.kind, ObjKind::Mesh(_)))
        .filter(|o| !s.selected_only || app.selection.contains(&o.id))
        .map(|o| o.id)
        .filter(|&id| onion::moves(&app.scene, id))
        .collect();
    let mut out = Vec::new();
    for id in ids {
        let Some((_, rm)) = app.eval(id) else { continue };
        let now = app.scene.world_matrix(id);
        let keys = chain_keys(app, id);
        let mut shown: Vec<Mat4> = vec![now];
        for g in s.ghost_frames(app.frame, &keys) {
            let m = onion::world_matrix_at(&app.scene, id, g.frame);
            // A ghost where the object already is (or another ghost) adds nothing.
            if shown.iter().any(|p| p.abs_diff_eq(m, 1e-4)) {
                continue;
            }
            shown.push(m);
            out.push((rm.clone(), m, s.ghost_color(g.offset)));
            if out.len() >= MAX_GHOSTS {
                return out;
            }
        }
    }
    out
}

/// Keyframes of the object and its parents (for "on keyframes" mode).
fn chain_keys(app: &App, id: ObjId) -> Vec<f32> {
    let mut keys = Vec::new();
    let mut cur = app.scene.get(id);
    let mut guard = 0;
    while let Some(o) = cur {
        keys.extend(o.action.key_frames());
        cur = o.parent.and_then(|p| app.scene.get(p));
        guard += 1;
        if guard > 64 {
            break;
        }
    }
    keys.sort_by(f32::total_cmp);
    keys.dedup_by(|a, b| (*a - *b).abs() < 0.5);
    keys
}

/// Onion skin settings (timeline menu and View menu).
pub fn settings_ui(app: &mut App, ui: &mut egui::Ui) {
    let s = &mut app.prefs.onion;
    ui.checkbox(&mut s.enabled, tr("Onion Skin"));
    egui::Grid::new("onion_settings").num_columns(2).show(ui, |ui| {
        ui.colored_label(egui::Color32::from_rgb(255, 130, 70), tr("Before"));
        ui.add(egui::DragValue::new(&mut s.before).update_while_editing(false).range(0..=10)).on_hover_text(tr("How many earlier frames to show"));
        ui.end_row();
        ui.colored_label(egui::Color32::from_rgb(90, 160, 255), tr("After"));
        ui.add(egui::DragValue::new(&mut s.after).update_while_editing(false).range(0..=10)).on_hover_text(tr("How many later frames to show"));
        ui.end_row();
        ui.label(tr("Every"));
        ui.add_enabled(!s.keyframes, egui::DragValue::new(&mut s.step).update_while_editing(false).range(1..=100).suffix(format!(" {}", tr("frames"))))
            .on_hover_text(tr("Frames between two ghosts"));
        ui.end_row();
        ui.label(tr("Opacity"));
        ui.add(egui::Slider::new(&mut s.opacity, 0.05..=1.0).show_value(true));
        ui.end_row();
    });
    ui.checkbox(&mut s.keyframes, tr("On keyframes only")).on_hover_text(tr("Ghosts on the nearest keyframes instead of every few frames"));
    ui.checkbox(&mut s.selected_only, tr("Selected objects only"));
}
