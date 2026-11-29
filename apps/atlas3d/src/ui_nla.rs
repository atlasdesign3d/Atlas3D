use crate::{app::App, actions::Act, tr};
use atlas_core::scene::ObjId;
use eframe::egui::{self, DragValue};

pub fn props(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    egui::CollapsingHeader::new(tr("Actions (NLA)")).default_open(true).show(ui, |ui| {
        if ui.button(tr("Save Action")).clicked() { Act::SaveAction.run(app, ui.ctx()); }
        ui.menu_button(tr("Add Action"), |ui| {
            for (index, action) in app.scene.actions.clone().iter().enumerate() {
                if ui.button(&action.name).clicked() {
                    app.scene.add_strip(id, index, app.frame);
                    app.scene.apply_animation(app.frame);
                    app.commit();
                    ui.close();
                }
            }
        });
        let clips: Vec<_> = app.scene.actions.iter().enumerate().filter(|(_,a)| a.clip.is_some() && a.target == Some(id)).map(|(i,a)| (i,a.name.clone())).collect();
        if !clips.is_empty() {
            if !clips.iter().any(|(i,_)| *i == app.rig_ui.clip_index) { app.rig_ui.clip_index = clips[0].0; }
            egui::ComboBox::from_id_salt("bake_clip").selected_text(app.scene.actions.get(app.rig_ui.clip_index).map(|a| a.name.clone()).unwrap_or_default()).show_ui(ui, |ui| {
                for (i,name) in clips { ui.selectable_value(&mut app.rig_ui.clip_index, i, name); }
            });
            if ui.button(tr("Bake Imported Clip to New Copy")).clicked() { Act::BakeImportedClip.run(app, ui.ctx()); }
        }
        let mut remove_action = None;
        let mut move_action: Option<(usize, usize)> = None;
        for (index, action) in app.scene.actions.clone().iter().enumerate() {
            ui.push_id(("action", index), |ui| {
                let (_, dropped) = ui.dnd_drop_zone::<(u8, usize), _>(egui::Frame::NONE, |ui| {
                  ui.horizontal(|ui| {
                    handle(ui, (0, index));
                    action_row(app, ui, index, action, &mut remove_action);
                  });
                });
                if let Some(from) = dropped { if from.0 == 0 { move_action = Some((from.1, index)); } }
            });
        }
        if let Some((from, to)) = move_action {
            if app.scene.move_action(from, to) { app.commit(); }
        }
        if let Some(index) = remove_action {
            let action = app.scene.actions.remove(index);
            for object in &mut app.scene.objects { object.strips.retain(|strip| strip.action != action.name); }
            app.scene.apply_animation(app.frame);
            app.commit();
        }
        let Some(object) = app.scene.get(id) else { return };
        let mut strips = object.strips.clone();
        let before = strips.clone();
        let mut remove = None;
        let mut duplicate = None;
        let mut reorder: Option<(usize, usize)> = None;
        for (index, strip) in strips.iter_mut().enumerate() {
            ui.push_id(index, |ui| {
                let (_, dropped) = ui.dnd_drop_zone::<(u8, usize), _>(egui::Frame::group(ui.style()), |ui| {
                    ui.horizontal(|ui| {
                        handle(ui, (1, index));
                        ui.label(&strip.action);
                        if ui.add_enabled(index > 0, egui::Button::new("▲")).on_hover_text(tr("Move Up")).clicked() { reorder = Some((index, index - 1)); }
                        if ui.add_enabled(index + 1 < before.len(), egui::Button::new("▼")).on_hover_text(tr("Move Down")).clicked() { reorder = Some((index, index + 1)); }
                    });
                    ui.checkbox(&mut strip.mute, tr("Mute"));
                    ui.checkbox(&mut strip.additive, tr("Additive layer"));
                    for (label, value, range) in [
                        (tr("Start"), &mut strip.start, -100000. ..=100000.),
                        (tr("Speed"), &mut strip.speed, 0.05 ..=100.),
                        (tr("Fade In"), &mut strip.blend_in, 0. ..=100000.),
                        (tr("Fade Out"), &mut strip.blend_out, 0. ..=100000.),
                        (tr("Influence"), &mut strip.influence, 0. ..=1.),
                    ] { ui.horizontal(|ui| { ui.label(label); ui.add(DragValue::new(value).range(range).speed(0.1)); }); }
                    ui.horizontal(|ui| { ui.label(tr("Repeats")); ui.add(DragValue::new(&mut strip.repeat).range(1..=10000)); });
                    if ui.button(tr("Move to Current Frame")).clicked() { strip.start = app.frame; }
                    if ui.button(tr("Duplicate")).clicked() { duplicate = Some(strip.clone()); }
                    if ui.button(tr("Delete")).clicked() { remove = Some(index); }
                });
                if let Some(from) = dropped { if from.0 == 1 { reorder = Some((from.1, index)); } }
            });
        }
        if let Some((from, to)) = reorder {
            if from < strips.len() && to < strips.len() && from != to { let s = strips.remove(from); strips.insert(to, s); }
        }
        if let Some(index) = remove { strips.remove(index); }
        if let Some(mut strip) = duplicate {
            if let Some(action) = app.scene.actions.iter().find(|a| a.name == strip.action) { strip.start += strip.duration(action); }
            strips.push(strip);
        }
        if before != strips {
            for strip in &strips {
                if let Some(action) = app.scene.actions.iter().find(|a| a.name == strip.action) {
                    app.scene.frame_end = app.scene.frame_end.max((strip.start + strip.duration(action)).ceil() as i32);
                }
            }
            app.scene.get_mut(id).unwrap().strips = strips;
            app.scene.apply_animation(app.frame);
            app.commit();
        }
        if ui.button(tr("Bake Actions")).clicked() { Act::BakeActions.run(app, ui.ctx()); }
    });
}

/// Grip to drag a row by; works with a finger as well as a mouse.
fn handle(ui: &mut egui::Ui, payload: (u8, usize)) {
    let id = ui.scope_id().with(("nla_drag", payload));
    ui.dnd_drag_source(id, payload, |ui| {
        ui.label(egui::RichText::new("☰").size(18.0));
    }).response.on_hover_text(tr("Drag to reorder"));
}

fn action_row(app: &mut App, ui: &mut egui::Ui, index: usize, action: &atlas_core::anim::NamedAction, remove: &mut Option<usize>) {
    let mut name = action.name.clone();
    if ui.text_edit_singleline(&mut name).changed() && !name.trim().is_empty()
        && !app.scene.actions.iter().any(|other| other.name == name && other.name != action.name) {
        app.scene.actions[index].name = name.clone();
        for object in &mut app.scene.objects {
            for strip in &mut object.strips {
                if strip.action == action.name { strip.action = name.clone(); }
            }
        }
        app.commit();
    }
    if ui.button(tr("Delete Action")).clicked() { *remove = Some(index); }
}
