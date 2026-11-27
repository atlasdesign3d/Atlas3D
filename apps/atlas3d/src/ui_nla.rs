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
        for (index, action) in app.scene.actions.clone().iter().enumerate() {
            ui.push_id(("action", index), |ui| {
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
                if ui.button(tr("Delete Action")).clicked() { remove_action = Some(index); }
            });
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
        for (index, strip) in strips.iter_mut().enumerate() {
            ui.push_id(index, |ui| {
                ui.group(|ui| {
                    ui.label(&strip.action);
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
            });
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
