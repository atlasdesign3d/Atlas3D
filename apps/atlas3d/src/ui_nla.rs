use crate::ui::icons::{self, Icon};
use crate::ui::primitives::{card_frame, disclosure, icon_button, secondary_button, toggle_row};
use crate::ui::tokens;
use crate::{actions::Act, app::App, tr};
use atlas_core::scene::ObjId;
use eframe::egui::{self, DragValue, Vec2};

pub fn props(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    let strip_count = app.scene.get(id).map_or(0, |o| o.strips.len());
    let badge = if strip_count > 0 { Some(strip_count.to_string()) } else { None };
    disclosure(ui, ("nla", id), tr("Actions (NLA)"), strip_count > 0, badge.as_deref(), |ui| {
        let t = tokens::of(ui);
        let row_h = tokens::row_height(ui);
        ui.horizontal_wrapped(|ui| {
            if secondary_button(ui, Some(Icon::Save), tr("Save Action"), Vec2::ZERO).clicked() {
                Act::SaveAction.run(app, ui.ctx());
            }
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
        });

        let clips: Vec<_> = app
            .scene
            .actions
            .iter()
            .enumerate()
            .filter(|(_, a)| a.clip.is_some() && a.target == Some(id))
            .map(|(i, a)| (i, a.name.clone()))
            .collect();
        if !clips.is_empty() {
            if !clips.iter().any(|(i, _)| *i == app.rig_ui.clip_index) {
                app.rig_ui.clip_index = clips[0].0;
            }
            egui::ComboBox::from_id_salt("bake_clip")
                .selected_text(
                    app.scene
                        .actions
                        .get(app.rig_ui.clip_index)
                        .map(|a| a.name.clone())
                        .unwrap_or_default(),
                )
                .show_ui(ui, |ui| {
                    for (i, name) in clips {
                        ui.selectable_value(&mut app.rig_ui.clip_index, i, name);
                    }
                });
            if secondary_button(ui, None, tr("Bake Imported Clip to New Copy"), Vec2::ZERO).clicked() {
                Act::BakeImportedClip.run(app, ui.ctx());
            }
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
                if let Some(from) = dropped {
                    if from.0 == 0 {
                        move_action = Some((from.1, index));
                    }
                }
            });
        }
        if let Some((from, to)) = move_action {
            if app.scene.move_action(from, to) {
                app.commit();
            }
        }
        if let Some(index) = remove_action {
            let action = app.scene.actions.remove(index);
            for object in &mut app.scene.objects {
                object.strips.retain(|strip| strip.action != action.name);
            }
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
                let (_, dropped) = ui.dnd_drop_zone::<(u8, usize), _>(card_frame(&t), |ui| {
                    ui.horizontal(|ui| {
                        handle(ui, (1, index));
                        ui.label(&strip.action);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if icon_button(ui, Some(Icon::Trash), "", false, Vec2::splat(row_h))
                                .on_hover_text(tr("Delete"))
                                .clicked()
                            {
                                remove = Some(index);
                            }
                            ui.add_enabled_ui(index + 1 < before.len(), |ui| {
                                if icon_button(ui, Some(Icon::ChevronDown), "", false, Vec2::splat(row_h))
                                    .on_hover_text(tr("Move Down"))
                                    .clicked()
                                {
                                    reorder = Some((index, index + 1));
                                }
                            });
                            ui.add_enabled_ui(index > 0, |ui| {
                                if icon_button(ui, Some(Icon::ChevronUp), "", false, Vec2::splat(row_h))
                                    .on_hover_text(tr("Move Up"))
                                    .clicked()
                                {
                                    reorder = Some((index, index - 1));
                                }
                            });
                        });
                    });
                    toggle_row(ui, tr("Mute"), &mut strip.mute);
                    toggle_row(ui, tr("Additive layer"), &mut strip.additive);
                    for (label, value, range) in [
                        (tr("Start"), &mut strip.start, -100000.0..=100000.0),
                        (tr("Speed"), &mut strip.speed, 0.05..=100.0),
                        (tr("Fade In"), &mut strip.blend_in, 0.0..=100000.0),
                        (tr("Fade Out"), &mut strip.blend_out, 0.0..=100000.0),
                        (tr("Influence"), &mut strip.influence, 0.0..=1.0),
                    ] {
                        ui.horizontal(|ui| {
                            ui.label(label);
                            ui.add(DragValue::new(value).range(range).speed(0.1));
                        });
                    }
                    ui.horizontal(|ui| {
                        ui.label(tr("Repeats"));
                        ui.add(DragValue::new(&mut strip.repeat).range(1..=10000));
                    });
                    ui.horizontal_wrapped(|ui| {
                        if secondary_button(ui, None, tr("Move to Current Frame"), Vec2::ZERO).clicked() {
                            strip.start = app.frame;
                        }
                        if secondary_button(ui, Some(Icon::Duplicate), tr("Duplicate"), Vec2::ZERO).clicked() {
                            duplicate = Some(strip.clone());
                        }
                    });
                });
                if let Some(from) = dropped {
                    if from.0 == 1 {
                        reorder = Some((from.1, index));
                    }
                }
            });
        }
        if let Some((from, to)) = reorder {
            if from < strips.len() && to < strips.len() && from != to {
                let s = strips.remove(from);
                strips.insert(to, s);
            }
        }
        if let Some(index) = remove {
            strips.remove(index);
        }
        if let Some(mut strip) = duplicate {
            if let Some(action) = app.scene.actions.iter().find(|a| a.name == strip.action) {
                strip.start += strip.duration(action);
            }
            strips.push(strip);
        }
        if before != strips {
            for strip in &strips {
                if let Some(action) = app.scene.actions.iter().find(|a| a.name == strip.action) {
                    app.scene.frame_end = app
                        .scene
                        .frame_end
                        .max((strip.start + strip.duration(action)).ceil() as i32);
                }
            }
            app.scene.get_mut(id).unwrap().strips = strips;
            app.scene.apply_animation(app.frame);
            app.commit();
        }
        if secondary_button(ui, None, tr("Bake Actions"), Vec2::ZERO).clicked() {
            Act::BakeActions.run(app, ui.ctx());
        }
    });
}

/// Grip to drag a row by; works with a finger as well as a mouse.
fn handle(ui: &mut egui::Ui, payload: (u8, usize)) {
    let t = tokens::of(ui);
    let id = ui.scope_id().with(("nla_drag", payload));
    ui.dnd_drag_source(id, payload, |ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), egui::Sense::hover());
        icons::paint(ui.painter(), rect, Icon::Grip, t.ink_muted);
    })
    .response
    .on_hover_text(tr("Drag to reorder"));
}

fn action_row(
    app: &mut App,
    ui: &mut egui::Ui,
    index: usize,
    action: &atlas_core::anim::NamedAction,
    remove: &mut Option<usize>,
) {
    let mut name = action.name.clone();
    if ui.text_edit_singleline(&mut name).changed()
        && !name.trim().is_empty()
        && !app
            .scene
            .actions
            .iter()
            .any(|other| other.name == name && other.name != action.name)
    {
        app.scene.actions[index].name = name.clone();
        for object in &mut app.scene.objects {
            for strip in &mut object.strips {
                if strip.action == action.name {
                    strip.action = name.clone();
                }
            }
        }
        app.commit();
    }
    let row_h = tokens::row_height(ui);
    if icon_button(ui, Some(Icon::Trash), "", false, Vec2::splat(row_h))
        .on_hover_text(tr("Delete Action"))
        .clicked()
    {
        *remove = Some(index);
    }
}
