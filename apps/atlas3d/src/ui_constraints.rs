//! Constraints and Drivers properties panel UI.

use crate::app::App;
use crate::tr;
use crate::ui::icons::Icon;
use crate::ui::primitives::{hairline_sep, icon_button, secondary_button, show_card};
use crate::ui::scrub::elastic_scrub;
use crate::ui::tokens::{self, space, type_scale};
use atlas_core::constraints::{
    prop_label, set_child_of_offset, AimAxis, Constraint, ConstraintKind, Driver, DRIVER_PROPS,
};
use atlas_core::expr::Expr;
use atlas_core::scene::ObjId;
use eframe::egui::{self, RichText, Vec2};

pub fn constraint_props(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    let t = tokens::of(ui);
    let row_h = tokens::row_height(ui);
    let Some(o) = app.scene.get(id) else { return };
    let mut constraints = o.constraints.clone();
    let mut drivers = o.drivers.clone();

    // ------------------------------------------------------------------ Constraints Section
    if crate::ui::shell::is_touch_ui(ui.ctx()) {
        if secondary_button(
            ui,
            Some(Icon::Plus),
            tr("Add Constraint..."),
            Vec2::new(ui.available_width(), row_h),
        )
        .clicked()
        {
            crate::ui::mobile_menu::toggle(
                ui.ctx(),
                crate::ui::mobile_menu::MenuKind::AddConstraint(id),
            );
        }
    } else {
        ui.scope(|ui| {
            ui.menu_button(RichText::new(format!("+ {}", tr("Add Constraint..."))).color(t.ink_primary), |ui| {
                for (type_id, name) in [
                    ("copy_location", "Copy Location"),
                    ("copy_rotation", "Copy Rotation"),
                    ("copy_scale", "Copy Scale"),
                    ("track_to", "Track To"),
                    ("damped_track", "Damped Track"),
                    ("child_of", "Child Of"),
                    ("limit_location", "Limit Location"),
                    ("limit_rotation", "Limit Rotation"),
                    ("limit_scale", "Limit Scale"),
                    ("keep_volume", "Keep Volume"),
                ] {
                    if ui.button(tr(name)).clicked() {
                        let mut c = Constraint::default_for(type_id);
                        if c.kind.has_target() {
                            for &sel_id in &app.selection {
                                if !atlas_core::constraints::would_loop(&app.scene, id, sel_id) {
                                    c.kind.set_target(Some(sel_id));
                                    if type_id == "child_of" {
                                        if let Some(target_obj) = app.scene.get(sel_id) {
                                            set_child_of_offset(&mut c, o, target_obj);
                                        }
                                    }
                                    break;
                                }
                            }
                        }
                        constraints.push(c);
                        ui.close();
                    }
                }
            });
        });
    }

    if constraints.is_empty() {
        ui.label(
            RichText::new(tr(
                "Rules that tie this object to another (copy, aim, child of) or keep it within limits. Applied after animation in list order.",
            ))
            .color(t.ink_muted)
            .small(),
        );
    }

    let mut remove_c = None;
    let mut swap_c = None;
    let n_c = constraints.len();

    for (i, c) in constraints.iter_mut().enumerate() {
        show_card(ui, &t, |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut c.enabled, "").on_hover_text(tr("Enable"));
                ui.label(RichText::new(tr(c.kind.name())).color(t.ink_primary))
                    .on_hover_text(tr(c.kind.help()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let btn_sz = Vec2::splat(row_h);
                    if icon_button(ui, Some(Icon::Trash), "", false, btn_sz)
                        .on_hover_text(tr("Remove"))
                        .clicked()
                    {
                        remove_c = Some(i);
                    }
                    ui.add_enabled_ui(i + 1 < n_c, |ui| {
                        if icon_button(ui, Some(Icon::ChevronDown), "", false, btn_sz)
                            .on_hover_text(tr("Move down"))
                            .clicked()
                        {
                            swap_c = Some((i, i + 1));
                        }
                    });
                    ui.add_enabled_ui(i > 0, |ui| {
                        if icon_button(ui, Some(Icon::ChevronUp), "", false, btn_sz)
                            .on_hover_text(tr("Move up"))
                            .clicked()
                        {
                            swap_c = Some((i, i - 1));
                        }
                    });
                });
            });

            if !c.enabled {
                return;
            }

            // Target picker
            if c.kind.has_target() {
                let cur_target = c.kind.target();
                let target_name = cur_target
                    .and_then(|tid| app.scene.get(tid))
                    .map(|t_obj| t_obj.name.clone())
                    .unwrap_or_else(|| tr("None").to_string());
                let mut chosen_target = cur_target;

                ui.horizontal(|ui| {
                    ui.label(RichText::new(tr("Target")).color(t.ink_secondary));
                    egui::ComboBox::from_id_salt(format!("c_tgt_{i}"))
                        .selected_text(target_name)
                        .show_ui(ui, |ui| {
                            if ui.selectable_label(cur_target.is_none(), tr("None")).clicked() {
                                chosen_target = None;
                            }
                            for other in &app.scene.objects {
                                if !atlas_core::constraints::would_loop(&app.scene, id, other.id) {
                                    let is_sel = cur_target == Some(other.id);
                                    if ui.selectable_label(is_sel, &other.name).clicked() {
                                        chosen_target = Some(other.id);
                                    }
                                }
                            }
                        });
                });

                if chosen_target != cur_target {
                    c.kind.set_target(chosen_target);
                    if matches!(c.kind, ConstraintKind::ChildOf { .. }) {
                        if let Some(target_obj) = chosen_target.and_then(|tid| app.scene.get(tid)) {
                            set_child_of_offset(c, o, target_obj);
                        }
                    }
                }

                if c.kind.target().is_none() {
                    ui.label(
                        RichText::new(tr("Without a target this constraint does nothing."))
                            .size(type_scale::META)
                            .color(t.warn),
                    );
                }
            }

            match &mut c.kind {
                ConstraintKind::CopyLocation { axes, .. }
                | ConstraintKind::CopyRotation { axes, .. }
                | ConstraintKind::CopyScale { axes, .. } => {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(tr("Axis")).color(t.ink_secondary));
                        ui.toggle_value(&mut axes[0], "X");
                        ui.toggle_value(&mut axes[1], "Y");
                        ui.toggle_value(&mut axes[2], "Z");
                    });
                }
                ConstraintKind::TrackTo { axis, .. } | ConstraintKind::DampedTrack { axis, .. } => {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(tr("Aim Axis")).color(t.ink_secondary));
                        egui::ComboBox::from_id_salt(format!("c_aim_{i}"))
                            .selected_text(axis.label())
                            .show_ui(ui, |ui| {
                                for a in AimAxis::ALL {
                                    if ui.selectable_label(*axis == a, a.label()).clicked() {
                                        *axis = a;
                                    }
                                }
                            });
                    });
                }
                ConstraintKind::ChildOf { .. } => {
                    if let Some(target_obj) = c.kind.target().and_then(|tid| app.scene.get(tid)) {
                        if secondary_button(ui, None, tr("Set current position relative to target"), Vec2::ZERO).clicked() {
                            set_child_of_offset(c, o, target_obj);
                        }
                    }
                }
                ConstraintKind::LimitLocation { axes, min, max } => {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(tr("Axis")).color(t.ink_secondary));
                        ui.toggle_value(&mut axes[0], "X");
                        ui.toggle_value(&mut axes[1], "Y");
                        ui.toggle_value(&mut axes[2], "Z");
                    });
                    if axes[0] {
                        ui.horizontal(|ui| {
                            ui.label(tr("Min X"));
                            ui.add(egui::DragValue::new(&mut min.x).update_while_editing(false).speed(0.05).suffix(" m"));
                            ui.label(tr("Max X"));
                            ui.add(egui::DragValue::new(&mut max.x).update_while_editing(false).speed(0.05).suffix(" m"));
                        });
                    }
                    if axes[1] {
                        ui.horizontal(|ui| {
                            ui.label(tr("Min Y"));
                            ui.add(egui::DragValue::new(&mut min.y).update_while_editing(false).speed(0.05).suffix(" m"));
                            ui.label(tr("Max Y"));
                            ui.add(egui::DragValue::new(&mut max.y).update_while_editing(false).speed(0.05).suffix(" m"));
                        });
                    }
                    if axes[2] {
                        ui.horizontal(|ui| {
                            ui.label(tr("Min Z"));
                            ui.add(egui::DragValue::new(&mut min.z).update_while_editing(false).speed(0.05).suffix(" m"));
                            ui.label(tr("Max Z"));
                            ui.add(egui::DragValue::new(&mut max.z).update_while_editing(false).speed(0.05).suffix(" m"));
                        });
                    }
                }
                ConstraintKind::LimitRotation { axes, min_deg, max_deg } => {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(tr("Axis")).color(t.ink_secondary));
                        ui.toggle_value(&mut axes[0], "X");
                        ui.toggle_value(&mut axes[1], "Y");
                        ui.toggle_value(&mut axes[2], "Z");
                    });
                    if axes[0] {
                        ui.horizontal(|ui| {
                            ui.label(tr("Min X"));
                            ui.add(egui::DragValue::new(&mut min_deg.x).update_while_editing(false).speed(1.0).suffix(" deg"));
                            ui.label(tr("Max X"));
                            ui.add(egui::DragValue::new(&mut max_deg.x).update_while_editing(false).speed(1.0).suffix(" deg"));
                        });
                    }
                    if axes[1] {
                        ui.horizontal(|ui| {
                            ui.label(tr("Min Y"));
                            ui.add(egui::DragValue::new(&mut min_deg.y).update_while_editing(false).speed(1.0).suffix(" deg"));
                            ui.label(tr("Max Y"));
                            ui.add(egui::DragValue::new(&mut max_deg.y).update_while_editing(false).speed(1.0).suffix(" deg"));
                        });
                    }
                    if axes[2] {
                        ui.horizontal(|ui| {
                            ui.label(tr("Min Z"));
                            ui.add(egui::DragValue::new(&mut min_deg.z).update_while_editing(false).speed(1.0).suffix(" deg"));
                            ui.label(tr("Max Z"));
                            ui.add(egui::DragValue::new(&mut max_deg.z).update_while_editing(false).speed(1.0).suffix(" deg"));
                        });
                    }
                }
                ConstraintKind::LimitScale { axes, min, max } => {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(tr("Axis")).color(t.ink_secondary));
                        ui.toggle_value(&mut axes[0], "X");
                        ui.toggle_value(&mut axes[1], "Y");
                        ui.toggle_value(&mut axes[2], "Z");
                    });
                    if axes[0] {
                        ui.horizontal(|ui| {
                            ui.label(tr("Min X"));
                            ui.add(egui::DragValue::new(&mut min.x).update_while_editing(false).speed(0.01));
                            ui.label(tr("Max X"));
                            ui.add(egui::DragValue::new(&mut max.x).update_while_editing(false).speed(0.01));
                        });
                    }
                    if axes[1] {
                        ui.horizontal(|ui| {
                            ui.label(tr("Min Y"));
                            ui.add(egui::DragValue::new(&mut min.y).update_while_editing(false).speed(0.01));
                            ui.label(tr("Max Y"));
                            ui.add(egui::DragValue::new(&mut max.y).update_while_editing(false).speed(0.01));
                        });
                    }
                    if axes[2] {
                        ui.horizontal(|ui| {
                            ui.label(tr("Min Z"));
                            ui.add(egui::DragValue::new(&mut min.z).update_while_editing(false).speed(0.01));
                            ui.label(tr("Max Z"));
                            ui.add(egui::DragValue::new(&mut max.z).update_while_editing(false).speed(0.01));
                        });
                    }
                }
                ConstraintKind::KeepVolume { axis } => {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(tr("Stretch Axis")).color(t.ink_secondary));
                        for (idx, label) in [(0, "X"), (1, "Y"), (2, "Z")] {
                            if ui.selectable_label(*axis == idx, label).clicked() {
                                *axis = idx;
                            }
                        }
                    });
                }
            }

            elastic_scrub(ui, ("c_inf", id, i), tr("Influence"), &mut c.influence, 0.0, 1.0, 0.02, "", false);
        });
        ui.add_space(space::XS);
    }

    if let Some(i) = remove_c {
        constraints.remove(i);
    }
    if let Some((a, b)) = swap_c {
        constraints.swap(a, b);
    }

    // ------------------------------------------------------------------ Drivers Section
    ui.add_space(space::SM);
    hairline_sep(ui);
    ui.label(RichText::new(tr("Drivers")).font(tokens::font_semibold(type_scale::TITLE)).color(t.ink_primary));
    ui.add_space(space::XS);
    if secondary_button(ui, Some(Icon::Plus), tr("Add Driver"), Vec2::ZERO).clicked() {
        let mut d = Driver::default();
        for &sel_id in &app.selection {
            if !atlas_core::constraints::would_loop(&app.scene, id, sel_id) {
                d.source = Some(sel_id);
                break;
            }
        }
        drivers.push(d);
    }

    if drivers.is_empty() {
        ui.label(
            RichText::new(tr(
                "A property of this object follows another object's property (or time) through a safe formula: x is the other value, t is seconds. E.g. x * 2, sin(t * 3) * 0.2, clamp(x, 0, 1) * 100.",
            ))
            .color(t.ink_muted)
            .small(),
        );
    }

    let mut remove_d = None;

    for (i, d) in drivers.iter_mut().enumerate() {
        show_card(ui, &t, |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut d.enabled, "").on_hover_text(tr("Enable"));
                let src_name = d.source.and_then(|sid| app.scene.get(sid)).map(|s| s.name.as_str()).unwrap_or("t");
                let label = format!("{} <- {} / {}", tr(prop_label(&d.prop)), src_name, tr(prop_label(&d.source_prop)));
                ui.add(egui::Label::new(RichText::new(label).color(t.ink_primary)).truncate());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if icon_button(ui, Some(Icon::Trash), "", false, Vec2::splat(row_h))
                        .on_hover_text(tr("Remove"))
                        .clicked()
                    {
                        remove_d = Some(i);
                    }
                });
            });

            if !d.enabled {
                return;
            }

            // Driven property ComboBox
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Driven Property")).color(t.ink_secondary));
                egui::ComboBox::from_id_salt(format!("d_drv_prop_{i}"))
                    .selected_text(tr(prop_label(&d.prop)))
                    .show_ui(ui, |ui| {
                        for p in DRIVER_PROPS {
                            if ui.selectable_label(d.prop == p, tr(prop_label(p))).clicked() {
                                d.prop = p.to_string();
                            }
                        }
                    });
            });

            // Source object ComboBox
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Source Object")).color(t.ink_secondary));
                let cur_src_name = d
                    .source
                    .and_then(|sid| app.scene.get(sid))
                    .map(|s| s.name.clone())
                    .unwrap_or_else(|| tr("None (time t only)").to_string());
                egui::ComboBox::from_id_salt(format!("d_src_{i}"))
                    .selected_text(cur_src_name)
                    .show_ui(ui, |ui| {
                        if ui.selectable_label(d.source.is_none(), tr("None (time t only)")).clicked() {
                            d.source = None;
                        }
                        for other in &app.scene.objects {
                            if !atlas_core::constraints::would_loop(&app.scene, id, other.id) {
                                let is_sel = d.source == Some(other.id);
                                if ui.selectable_label(is_sel, &other.name).clicked() {
                                    d.source = Some(other.id);
                                }
                            }
                        }
                    });
            });

            // If source object is chosen: Source property ComboBox
            if d.source.is_some() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tr("Source Property")).color(t.ink_secondary));
                    egui::ComboBox::from_id_salt(format!("d_src_prop_{i}"))
                        .selected_text(tr(prop_label(&d.source_prop)))
                        .show_ui(ui, |ui| {
                            for p in DRIVER_PROPS {
                                if ui.selectable_label(d.source_prop == p, tr(prop_label(p))).clicked() {
                                    d.source_prop = p.to_string();
                                }
                            }
                        });
                });
            }

            // Formula text edit
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Formula")).color(t.ink_secondary));
                ui.text_edit_singleline(&mut d.expr);
            });

            // Live validation feedback
            match Expr::parse(&d.expr) {
                Ok(parsed) => {
                    let x = d
                        .source
                        .and_then(|sid| app.scene.get(sid))
                        .map(|s| atlas_core::constraints::read_object_prop(s, &d.source_prop))
                        .unwrap_or(0.0);
                    let fps = app.scene.fps.max(1) as f32;
                    let val = parsed.eval_f32(x, app.frame / fps);
                    ui.label(
                        RichText::new(format!("{}: {:.3}", tr("Evaluated value"), val))
                            .font(egui::FontId::monospace(type_scale::META))
                            .color(t.ok),
                    );
                }
                Err(err) => {
                    ui.label(
                        RichText::new(format!("{}: {err}", tr("Invalid formula")))
                            .size(type_scale::META)
                            .color(t.danger),
                    );
                }
            }
        });
        ui.add_space(space::XS);
    }

    if let Some(i) = remove_d {
        drivers.remove(i);
    }

    // Apply changes to object and record undo label if changed
    let o = app.scene.get_mut(id).unwrap();
    if o.constraints != constraints || o.drivers != drivers {
        o.constraints = constraints;
        o.drivers = drivers;
        app.scene.apply_constraints_and_drivers(app.frame);
        app.label("Constraint / Driver");
    }
}
