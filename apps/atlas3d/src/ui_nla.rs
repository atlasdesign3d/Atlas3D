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
                            ui.add(DragValue::new(value).update_while_editing(false).range(range).speed(0.1));
                        });
                    }
                    ui.horizontal(|ui| {
                        ui.label(tr("Repeats"));
                        ui.add(DragValue::new(&mut strip.repeat).update_while_editing(false).range(1..=10000));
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

/// Visual NLA strip timeline view rendered inside the unified bottom Timeline panel (`NLA` tab).
pub fn timeline_view(app: &mut App, ui: &mut egui::Ui, compact: bool) {
    use crate::ui::primitives::{paint_well, hairline_vsep};
    use crate::ui::tokens::{radius, space, type_scale};
    use eframe::egui::{Align2, Color32, CornerRadius, FontId, Pos2, Rect, RichText, Sense, Stroke, StrokeKind};

    let t = tokens::of(ui);
    let active_id = app.active();
    let h = if compact { space::ROW_TOUCH } else { 24.0 };

    // Mini NLA action bar: Save Action, Add Action, Bake Actions.
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = space::XS;
        let has_active = active_id.is_some();
        ui.add_enabled_ui(has_active, |ui| {
            if secondary_button(ui, Some(Icon::Save), tr("Save Action"), Vec2::new(0.0, h)).clicked() {
                Act::SaveAction.run(app, ui.ctx());
            }
            if let Some(id) = active_id {
                ui.menu_button(tr("Add Action"), |ui| {
                    if app.scene.actions.is_empty() {
                        ui.label(RichText::new(tr("Save an action first.")).color(t.ink_muted));
                    }
                    for (index, action) in app.scene.actions.clone().iter().enumerate() {
                        if ui.button(&action.name).clicked() {
                            app.scene.add_strip(id, index, app.frame);
                            app.scene.apply_animation(app.frame);
                            app.commit();
                            ui.close();
                        }
                    }
                });
            }
            if secondary_button(ui, None, tr("Bake Actions"), Vec2::new(0.0, h)).clicked() {
                Act::BakeActions.run(app, ui.ctx());
            }
        });
        if !compact {
            hairline_vsep(ui, 18.0);
            ui.label(
                RichText::new(format!("{}: {}", tr("Actions (NLA)"), app.scene.actions.len()))
                    .size(type_scale::META)
                    .color(t.ink_muted),
            );
        }
    });
    ui.add_space(2.0);

    // Collect objects that have NLA strips (plus active object so users can see its empty track).
    let mut track_objs: Vec<ObjId> = app
        .scene
        .objects
        .iter()
        .filter(|o| !o.strips.is_empty())
        .map(|o| o.id)
        .collect();
    if let Some(id) = active_id {
        if !track_objs.contains(&id) {
            track_objs.insert(0, id);
        }
    }

    if track_objs.is_empty() {
        ui.centered_and_justified(|ui| {
            ui.label(
                RichText::new(tr("Select an animated object and click Save Action to stack NLA strips."))
                    .color(t.ink_muted),
            );
        });
        return;
    }

    let avail = ui.available_rect_before_wrap();
    if avail.height() < 32.0 || avail.width() < 80.0 {
        return;
    }
    let rect = Rect::from_min_size(
        avail.min + Vec2::new(2.0, 0.0),
        Vec2::new((avail.width() - 4.0).max(40.0), (avail.height() - 2.0).max(32.0)),
    );
    let resp = ui.allocate_rect(rect, Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    paint_well(&painter, rect, radius::CTRL, &t, t.hairline);

    let label_w = if compact { 76.0 } else { 124.0 };
    let ruler_h = 18.0;
    let row_h = if compact { 26.0 } else { 22.0 };
    let track_x0 = rect.min.x + label_w;
    let track_w = (rect.max.x - track_x0 - 8.0).max(40.0);

    let (s, e) = (
        app.scene.frame_start as f32,
        app.scene.frame_end.max(app.scene.frame_start + 1) as f32,
    );
    let x_of = |f: f32| track_x0 + (f - s) / (e - s) * track_w;
    let f_of = |x: f32| s + (x - track_x0) / track_w * (e - s);

    // Label column separator & header
    painter.line_segment(
        [Pos2::new(track_x0, rect.min.y), Pos2::new(track_x0, rect.max.y)],
        Stroke::new(1.0, t.hairline),
    );
    painter.line_segment(
        [Pos2::new(rect.min.x, rect.min.y + ruler_h), Pos2::new(rect.max.x, rect.min.y + ruler_h)],
        Stroke::new(1.0, t.hairline),
    );
    painter.text(
        Pos2::new(rect.min.x + 8.0, rect.min.y + ruler_h * 0.5),
        Align2::LEFT_CENTER,
        tr("NLA Tracks"),
        FontId::proportional(type_scale::META),
        t.ink_muted,
    );

    // Frame ruler ticks
    let span = e - s;
    let step = [1, 2, 5, 10, 20, 50, 100, 200, 500, 1000]
        .into_iter()
        .find(|st| span / *st as f32 * 48.0 < track_w)
        .unwrap_or(1000);
    let mut f = (s as i32 / step) * step;
    while f as f32 <= e {
        if f as f32 >= s {
            let x = x_of(f as f32);
            painter.line_segment(
                [Pos2::new(x, rect.min.y + ruler_h), Pos2::new(x, rect.max.y)],
                Stroke::new(1.0, t.hairline),
            );
            painter.text(
                Pos2::new(x, rect.min.y + 2.0),
                Align2::CENTER_TOP,
                f.to_string(),
                FontId::monospace(type_scale::META),
                t.ink_muted,
            );
        }
        f += step;
    }

    // Persistent drag state for moving NLA strips horizontally.
    let drag_id = ui.scope_id().with("nla_strip_drag");
    let mut strip_drag: Option<(ObjId, usize, f32)> =
        ui.ctx().data(|d| d.get_temp(drag_id));

    let mut hit_strip: Option<(ObjId, usize, f32)> = None;
    let pointer = ui.ctx().pointer_latest_pos();

    // Draw rows & strips
    let mut row_idx = 0usize;
    for &oid in &track_objs {
        let Some(obj) = app.scene.get(oid) else { continue };
        let y0 = rect.min.y + ruler_h + 2.0 + row_idx as f32 * row_h;
        if y0 > rect.max.y - 12.0 {
            break;
        }
        let name_col = if active_id == Some(oid) { t.ink_primary } else { t.ink_secondary };
        let clip = painter.with_clip_rect(Rect::from_min_max(
            Pos2::new(rect.min.x + 6.0, y0),
            Pos2::new(track_x0 - 4.0, y0 + row_h),
        ));
        clip.text(
            Pos2::new(rect.min.x + 8.0, y0 + row_h * 0.5),
            Align2::LEFT_CENTER,
            &obj.name,
            FontId::proportional(type_scale::META),
            name_col,
        );
        if obj.strips.is_empty() {
            painter.text(
                Pos2::new(track_x0 + 8.0, y0 + row_h * 0.5),
                Align2::LEFT_CENTER,
                tr("No strips"),
                FontId::proportional(type_scale::META),
                t.ink_muted,
            );
            row_idx += 1;
            continue;
        }
        for (si, strip) in obj.strips.iter().enumerate() {
            let sy = rect.min.y + ruler_h + 2.0 + (row_idx + si) as f32 * row_h;
            if sy > rect.max.y - 10.0 {
                break;
            }
            let dur = app
                .scene
                .actions
                .iter()
                .find(|a| a.name == strip.action)
                .map(|a| strip.duration(a))
                .unwrap_or(24.0)
                .max(1.0);
            let x0 = x_of(strip.start).clamp(track_x0, rect.max.x - 6.0);
            let x1 = x_of(strip.start + dur).clamp(x0 + 16.0, rect.max.x - 4.0);
            let bar = Rect::from_min_max(Pos2::new(x0, sy + 2.0), Pos2::new(x1, sy + row_h - 3.0));
            let hovered = pointer.is_some_and(|p| bar.contains(p));
            if hovered {
                hit_strip = Some((oid, si, strip.start));
            }
            let base_col = if strip.mute {
                t.ink_muted
            } else if strip.additive {
                t.ok
            } else {
                t.accent
            };
            let fill = if hovered {
                base_col.gamma_multiply(0.55)
            } else {
                base_col.gamma_multiply(0.32)
            };
            painter.rect_filled(bar, CornerRadius::same(radius::KEYCAP), fill);
            painter.rect_stroke(bar, CornerRadius::same(radius::KEYCAP), Stroke::new(1.0, base_col), StrokeKind::Inside);
            let lbl = if strip.mute {
                format!("{} ({})", strip.action, tr("Mute"))
            } else {
                strip.action.clone()
            };
            let bar_clip = painter.with_clip_rect(bar.shrink(3.0));
            bar_clip.text(
                Pos2::new(bar.min.x + 5.0, bar.center().y),
                Align2::LEFT_CENTER,
                lbl,
                FontId::proportional(type_scale::META),
                t.ink_primary,
            );
        }
        row_idx += obj.strips.len().max(1);
    }

    // Playhead
    let px = x_of(app.frame).clamp(track_x0, rect.max.x - 2.0);
    painter.line_segment(
        [Pos2::new(px, rect.min.y), Pos2::new(px, rect.max.y)],
        Stroke::new(2.0, t.accent),
    );
    let head_w = 34.0;
    let head_cx = px.clamp(track_x0 + head_w * 0.5, rect.max.x - head_w * 0.5 - 2.0);
    let head = Rect::from_center_size(Pos2::new(head_cx, rect.min.y + 8.5), Vec2::new(head_w, 15.0));
    painter.rect_filled(head, CornerRadius::same(radius::KEYCAP), t.accent);
    let head_ink = if t.dark { t.bg_deep } else { Color32::WHITE };
    painter.text(
        head.center(),
        Align2::CENTER_CENTER,
        (app.frame as i32).to_string(),
        FontId::monospace(type_scale::META),
        head_ink,
    );

    // Strip drag or playhead scrub interaction
    if resp.drag_started_by(egui::PointerButton::Primary) {
        if let Some((oid, si, orig_start)) = hit_strip {
            let grab_f = pointer.map(|p| f_of(p.x)).unwrap_or(orig_start);
            strip_drag = Some((oid, si, orig_start - grab_f));
        }
    }
    if let Some((oid, si, offset_f)) = strip_drag {
        if resp.dragged_by(egui::PointerButton::Primary) {
            if let Some(p) = pointer {
                let next_start = (f_of(p.x) + offset_f).round();
                if let Some(o) = app.scene.get_mut(oid) {
                    if let Some(st) = o.strips.get_mut(si) {
                        if (st.start - next_start).abs() > 0.01 {
                            st.start = next_start;
                            app.scene.apply_animation(app.frame);
                        }
                    }
                }
            }
        } else {
            strip_drag = None;
            app.label("Move NLA Strip");
            app.commit();
        }
    } else if (resp.clicked() || resp.dragged_by(egui::PointerButton::Primary))
        && pointer.is_some_and(|p| p.x >= track_x0)
    {
        if let Some(p) = pointer {
            app.set_frame(f_of(p.x).round().clamp(s, e));
        }
    }
    ui.ctx().data_mut(|d| d.insert_temp(drag_id, strip_drag));
}
