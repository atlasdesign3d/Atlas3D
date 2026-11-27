use crate::{actions::Act, app::App, tr};
use atlas_core::{lipsync::MouthTarget, scene::ObjId};
use eframe::egui::{self, DragValue};

pub fn props(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    egui::CollapsingHeader::new(tr("Attachments and Lip Sync")).default_open(true).show(ui, |ui| {
        let mut object = app.scene.get(id).unwrap().clone();
        egui::ComboBox::from_id_salt("anchor_target").selected_text(object.anchor_target.and_then(|t| app.scene.get(t)).map(|o| o.name.as_str()).unwrap_or(tr("Object"))).show_ui(ui, |ui| {
            for target in &app.scene.objects {
                if target.id != id { ui.selectable_value(&mut object.anchor_target, Some(target.id), &target.name); }
            }
        });
        egui::ComboBox::from_id_salt("anchor_bone").selected_text(object.anchor_bone.as_deref().unwrap_or(tr("Object"))).show_ui(ui, |ui| {
            ui.selectable_value(&mut object.anchor_bone, None, tr("Object"));
            if let Some(arm) = object.anchor_target.and_then(|t| app.scene.get(t)).and_then(|o| o.armature()) {
                for bone in &arm.bones { ui.selectable_value(&mut object.anchor_bone, Some(bone.name.clone()), &bone.name); }
            }
        });
        ui.label(tr("Grip Offset"));
        if let Some(event) = object.attachments.iter_mut().filter(|e| e.frame <= app.frame && e.target.is_some()).last() {
            let (scale, rotation, mut position) = event.offset.to_scale_rotation_translation();
            for axis in 0..3 { ui.add(DragValue::new(&mut position[axis]).speed(0.01)); }
            event.offset = glam::Mat4::from_scale_rotation_translation(scale, rotation, position);
        }
        let mut remove = None;
        for (index,event) in object.attachments.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(format!("{}: {:?} {:?}", event.frame, event.target, event.bone));
                if ui.button(tr("Delete")).clicked() { remove = Some(index); }
            });
        }
        if let Some(index) = remove { object.attachments.remove(index); }
        ui.separator();
        ui.label(tr("Audio"));
        egui::ComboBox::from_id_salt("lip_audio").selected_text(app.scene.sounds.get(object.lip_settings.audio_index).map(|c| c.short_name()).unwrap_or_default()).show_ui(ui, |ui| {
            for (index, clip) in app.scene.sounds.iter().enumerate() { ui.selectable_value(&mut object.lip_settings.audio_index, index, clip.short_name()); }
        });
        ui.label(tr("Mouth Target"));
        if let Some(arm) = object.armature() {
            let names: Vec<_> = arm.bones.iter().map(|b| b.name.clone()).collect();
            for name in names { if ui.selectable_label(matches!(&object.lip_settings.target, MouthTarget::Jaw(n) if *n == name), &name).clicked() { object.lip_settings.target = MouthTarget::Jaw(name); } }
        }
        for shape in &object.shape_keys.keys {
            let mut selected = matches!(&object.lip_settings.target, MouthTarget::Shapes(names) if names.contains(&shape.name));
            if ui.checkbox(&mut selected, &shape.name).changed() {
                if !matches!(object.lip_settings.target, MouthTarget::Shapes(_)) { object.lip_settings.target = MouthTarget::Shapes(Vec::new()); }
                if let MouthTarget::Shapes(names) = &mut object.lip_settings.target { names.retain(|n| n != &shape.name); if selected { names.push(shape.name.clone()); } }
            }
        }
        ui.label(tr("Preset")); ui.text_edit_singleline(&mut object.lip_settings.name);
        for (label,value,range) in [(tr("Attack"), &mut object.lip_settings.attack, 0. ..=1.), (tr("Release"), &mut object.lip_settings.release, 0. ..=1.), (tr("Jaw Angle"), &mut object.lip_settings.angle, 0. ..=45.)] { ui.label(label); ui.add(DragValue::new(value).range(range).speed(0.01)); }
        if object != *app.scene.get(id).unwrap() { *app.scene.get_mut(id).unwrap() = object; app.commit(); }
        for (act,label) in [(Act::AttachHere,"Attach Here"),(Act::ReleaseHere,"Release Here"),(Act::BakeAttachments,"Bake Attachments to New Copy"),(Act::GenerateLipSync,"Generate Lip Sync Copy")] { if ui.button(tr(label)).clicked() { act.run(app,ui.ctx()); } }
    });
}

pub fn run(app: &mut App, act: Act) {
    let Some(id) = app.active() else { return };
    let object = app.scene.get(id).unwrap().clone();
    let result: Result<(), String> = match act {
        Act::AttachHere => object
            .anchor_target
            .ok_or("Missing attachment target".into())
            .and_then(|target| {
                app.scene
                    .anchor_event(id, Some(target), object.anchor_bone, app.frame)
            }),
        Act::ReleaseHere => app.scene.anchor_event(id, None, None, app.frame),
        Act::BakeAttachments => app
            .scene
            .bake_attachments(id)
            .map(|_| ())
            .ok_or("Cannot bake attachments".into()),
        Act::GenerateLipSync => (|| {
            use rodio::Source;
            let clip = app
                .scene
                .sounds
                .get(object.lip_settings.audio_index)
                .ok_or("Missing audio")?
                .clone();
            let path = crate::media::resolve_media(&clip.file, app.file.as_deref());
            let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
            let decoder =
                rodio::Decoder::new(std::io::BufReader::new(file)).map_err(|e| e.to_string())?;
            let (rate, channels) = (
                decoder.sample_rate().get(),
                decoder.channels().get() as usize,
            );
            let samples: Vec<f32> = decoder.collect();
            app.scene.lipsync_copy(
                id,
                &clip,
                &samples,
                (channels, rate),
                object.lip_settings.target.clone(),
                &object.lip_settings,
            )?;
            Ok(())
        })(),
        _ => return,
    };
    match result {
        Ok(()) => {
            app.scene.apply_animation(app.frame);
            app.commit();
        }
        Err(error) => app.toast(error),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn synthetic_wav_uses_existing_decoder() {
        use rodio::Source;
        let samples: Vec<_> = (0..4410).map(|i| (i as f32 * 0.12).sin() * 0.5).collect();
        let wav = atlas_core::audio::encode_wav_i16(&samples, 1, 44100);
        let decoder = rodio::Decoder::new(std::io::Cursor::new(wav)).unwrap();
        let rate = decoder.sample_rate().get();
        let channels = decoder.channels().get() as usize;
        let decoded: Vec<f32> = decoder.collect();
        let env =
            atlas_core::lipsync::envelope(&decoded, channels, rate, 24, 1., &Default::default())
                .unwrap();
        assert_eq!(env.len(), 4);
        assert!(env[1].0 > 0.8);
    }
}
