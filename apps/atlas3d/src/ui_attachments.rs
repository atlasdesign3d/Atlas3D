use crate::ui::icons::Icon;
use crate::ui::primitives::{disclosure, hairline_sep, icon_button, secondary_button};
use crate::ui::scrub::{elastic_scrub, elastic_vec3};
use crate::ui::tokens::{self, space, type_scale};
use crate::{actions::Act, app::App, tr};
use atlas_core::{lipsync::MouthTarget, scene::ObjId};
use eframe::egui::{self, RichText, Vec2};

pub fn props(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    let Some(snapshot) = app.scene.get(id).cloned() else { return };
    let lip_active = matches!(&snapshot.lip_settings.target, MouthTarget::Jaw(n) if !n.is_empty())
        || matches!(&snapshot.lip_settings.target, MouthTarget::Shapes(v) if !v.is_empty());
    let has_data = snapshot.anchor_target.is_some() || !snapshot.attachments.is_empty() || lip_active;
    let count_str = if !snapshot.attachments.is_empty() {
        Some(snapshot.attachments.len().to_string())
    } else if has_data {
        Some(String::new())
    } else {
        None
    };

    let has_mouth_targets = snapshot.armature().is_some() || !snapshot.shape_keys.keys.is_empty();
    let show_lipsync = has_mouth_targets || !app.scene.sounds.is_empty() || lip_active;
    let title = if show_lipsync {
        tr("Attachments and Lip Sync")
    } else {
        tr("Attachments")
    };

    disclosure(
        ui,
        ("attach_lip", id),
        title,
        has_data,
        count_str.as_deref(),
        |ui| {
            let t = tokens::of(ui);
            let mut object = snapshot;

            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Target Object")).color(t.ink_secondary));
                egui::ComboBox::from_id_salt(("anchor_target", id))
                    .selected_text(
                        object
                            .anchor_target
                            .and_then(|tid| app.scene.get(tid))
                            .map(|o| o.name.as_str())
                            .unwrap_or(tr("None")),
                    )
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut object.anchor_target, None, tr("None"));
                        for target in &app.scene.objects {
                            if target.id != id {
                                ui.selectable_value(&mut object.anchor_target, Some(target.id), &target.name);
                            }
                        }
                    });
            });

            if object.anchor_target.is_some() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tr("Target Bone")).color(t.ink_secondary));
                    egui::ComboBox::from_id_salt(("anchor_bone", id))
                        .selected_text(object.anchor_bone.as_deref().unwrap_or(tr("Object")))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut object.anchor_bone, None, tr("Object"));
                            if let Some(arm) = object
                                .anchor_target
                                .and_then(|tid| app.scene.get(tid))
                                .and_then(|o| o.armature())
                            {
                                for bone in &arm.bones {
                                    ui.selectable_value(
                                        &mut object.anchor_bone,
                                        Some(bone.name.clone()),
                                        &bone.name,
                                    );
                                }
                            }
                        });
                });
            }

            if let Some(event) = object
                .attachments
                .iter_mut()
                .filter(|e| e.frame <= app.frame && e.target.is_some())
                .last()
            {
                ui.add_space(space::XS);
                ui.label(RichText::new(tr("Grip Offset")).color(t.ink_secondary));
                let (scale, rotation, mut position) = event.offset.to_scale_rotation_translation();
                if elastic_vec3(ui, ("grip_off", id), &mut position, 0.01, " m", None) {
                    event.offset = glam::Mat4::from_scale_rotation_translation(scale, rotation, position);
                }
            }

            let mut remove = None;
            let row_h = tokens::row_height(ui);
            for (index, event) in object.attachments.iter().enumerate() {
                ui.horizontal(|ui| {
                    let tgt_name = event
                        .target
                        .and_then(|tid| app.scene.get(tid))
                        .map(|o| o.name.as_str())
                        .unwrap_or(tr("None"));
                    let bone_suffix = event
                        .bone
                        .as_deref()
                        .map(|b| format!(" / {b}"))
                        .unwrap_or_default();
                    ui.label(
                        RichText::new(format!("f{:.0}: {tgt_name}{bone_suffix}", event.frame))
                            .size(type_scale::META)
                            .color(t.ink_secondary),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if icon_button(ui, Some(Icon::Trash), "", false, Vec2::splat(row_h))
                            .on_hover_text(tr("Delete"))
                            .clicked()
                        {
                            remove = Some(index);
                        }
                    });
                });
            }
            if let Some(index) = remove {
                object.attachments.remove(index);
            }

            ui.horizontal_wrapped(|ui| {
                if secondary_button(ui, Some(Icon::Constraints), tr("Attach Here"), Vec2::ZERO).clicked() {
                    Act::AttachHere.run(app, ui.ctx());
                }
                if secondary_button(ui, Some(Icon::Close), tr("Release Here"), Vec2::ZERO).clicked() {
                    Act::ReleaseHere.run(app, ui.ctx());
                }
                if !object.attachments.is_empty()
                    && secondary_button(ui, None, tr("Bake Attachments to New Copy"), Vec2::ZERO).clicked()
                {
                    Act::BakeAttachments.run(app, ui.ctx());
                }
            });

            if show_lipsync {
                hairline_sep(ui);

                ui.horizontal(|ui| {
                    ui.label(RichText::new(tr("Audio")).color(t.ink_secondary));
                    let audio_text = app
                        .scene
                        .sounds
                        .get(object.lip_settings.audio_index)
                        .map(|c| c.short_name())
                        .unwrap_or_else(|| tr("None").to_string());
                    egui::ComboBox::from_id_salt(("lip_audio", id))
                        .selected_text(audio_text)
                        .show_ui(ui, |ui| {
                            for (index, clip) in app.scene.sounds.iter().enumerate() {
                                ui.selectable_value(&mut object.lip_settings.audio_index, index, clip.short_name());
                            }
                        });
                });

                if has_mouth_targets {
                    ui.label(RichText::new(tr("Mouth Target")).color(t.ink_secondary));
                    if let Some(arm) = object.armature() {
                        let names: Vec<_> = arm.bones.iter().map(|b| b.name.clone()).collect();
                        ui.horizontal_wrapped(|ui| {
                            for name in names {
                                let selected = matches!(&object.lip_settings.target, MouthTarget::Jaw(n) if *n == name);
                                if ui.selectable_label(selected, &name).clicked() {
                                    object.lip_settings.target = MouthTarget::Jaw(name);
                                }
                            }
                        });
                    }
                    for shape in &object.shape_keys.keys {
                        let mut selected = matches!(&object.lip_settings.target, MouthTarget::Shapes(names) if names.contains(&shape.name));
                        if ui.checkbox(&mut selected, &shape.name).changed() {
                            if !matches!(object.lip_settings.target, MouthTarget::Shapes(_)) {
                                object.lip_settings.target = MouthTarget::Shapes(Vec::new());
                            }
                            if let MouthTarget::Shapes(names) = &mut object.lip_settings.target {
                                names.retain(|n| n != &shape.name);
                                if selected {
                                    names.push(shape.name.clone());
                                }
                            }
                        }
                    }
                }

                ui.horizontal(|ui| {
                    ui.label(RichText::new(tr("Preset")).color(t.ink_secondary));
                    ui.text_edit_singleline(&mut object.lip_settings.name);
                });
                elastic_scrub(ui, ("lip_attack", id), tr("Attack"), &mut object.lip_settings.attack, 0.0, 1.0, 0.01, "", false);
                elastic_scrub(ui, ("lip_release", id), tr("Release"), &mut object.lip_settings.release, 0.0, 1.0, 0.01, "", false);
                elastic_scrub(ui, ("lip_angle", id), tr("Jaw Angle"), &mut object.lip_settings.angle, 0.0, 45.0, 0.5, " deg", false);
                if secondary_button(ui, Some(Icon::Audio), tr("Generate Lip Sync Copy"), Vec2::ZERO).clicked() {
                    Act::GenerateLipSync.run(app, ui.ctx());
                }
            }

            if object != *app.scene.get(id).unwrap() {
                *app.scene.get_mut(id).unwrap() = object;
                app.commit();
            }
        },
    );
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
