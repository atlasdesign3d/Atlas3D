//! Constraints and Drivers properties panel UI.

use crate::app::App;
use crate::tr;
use atlas_core::constraints::{
    prop_label, set_child_of_offset, AimAxis, Constraint, ConstraintKind, Driver,
    DRIVER_PROPS,
};
use atlas_core::expr::Expr;
use atlas_core::scene::ObjId;
use eframe::egui::{self, Color32, RichText};

pub fn constraint_props(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    let Some(o) = app.scene.get(id) else { return };
    let mut constraints = o.constraints.clone();
    let mut drivers = o.drivers.clone();

    // ------------------------------------------------------------------ Constraints Section
    ui.heading(RichText::new(format!("⊡ {}", tr("Constraints"))));
    ui.scope(|ui| {
        ui.menu_button(RichText::new(format!("➕ {}", tr("Add Constraint…"))).strong(), |ui| {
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

    if constraints.is_empty() {
        ui.label(
            RichText::new(tr(
                "Rules that tie this object to another (copy, aim, child of) or keep it within limits. Applied after animation in list order.",
            ))
            .weak(),
        );
    }

    let mut remove_c = None;
    let mut swap_c = None;
    let n_c = constraints.len();

    for (i, c) in constraints.iter_mut().enumerate() {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut c.enabled, "").on_hover_text(tr("Enable"));
                if ui.small_button("🗑").on_hover_text(tr("Remove")).clicked() {
                    remove_c = Some(i);
                }
                if ui.add_enabled(i + 1 < n_c, egui::Button::new("⏷").small()).on_hover_text(tr("Move down")).clicked() {
                    swap_c = Some((i, i + 1));
                }
                if ui.add_enabled(i > 0, egui::Button::new("⏶").small()).on_hover_text(tr("Move up")).clicked() {
                    swap_c = Some((i, i - 1));
                }
                ui.label(RichText::new(format!("{}. {}", i + 1, tr(c.kind.name()))).strong()).on_hover_text(tr(c.kind.help()));
            });

            if !c.enabled {
                return;
            }

            // Target picker
            if c.kind.has_target() {
                let cur_target = c.kind.target();
                let target_name = cur_target
                    .and_then(|tid| app.scene.get(tid))
                    .map(|t| t.name.clone())
                    .unwrap_or_else(|| tr("None").to_string());
                let mut chosen_target = cur_target;

                ui.horizontal(|ui| {
                    ui.label(tr("Target"));
                    egui::ComboBox::from_id_salt(format!("c_tgt_{i}"))
                        .selected_text(target_name)
                        .show_ui(ui, |ui| {
                            if ui.selectable_label(cur_target.is_none(), tr("None")).clicked() {
                                chosen_target = None;
                            }
                            for other in &app.scene.objects {
                                if !atlas_core::constraints::would_loop(&app.scene, id, other.id) {
                                    let is_sel = cur_target == Some(other.id);
                                    if ui.selectable_label(is_sel, format!("{} {}", other.icon(), other.name)).clicked() {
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
                            .weak()
                            .color(Color32::from_rgb(220, 160, 40)),
                    );
                }
            }

            match &mut c.kind {
                ConstraintKind::CopyLocation { axes, .. }
                | ConstraintKind::CopyRotation { axes, .. }
                | ConstraintKind::CopyScale { axes, .. } => {
                    ui.horizontal(|ui| {
                        ui.label(tr("Axis"));
                        ui.toggle_value(&mut axes[0], "X");
                        ui.toggle_value(&mut axes[1], "Y");
                        ui.toggle_value(&mut axes[2], "Z");
                    });
                }
                ConstraintKind::TrackTo { axis, .. } | ConstraintKind::DampedTrack { axis, .. } => {
                    ui.horizontal(|ui| {
                        ui.label(tr("Aim Axis"));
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
                        if ui.button(tr("Set current position relative to target")).clicked() {
                            set_child_of_offset(c, o, target_obj);
                        }
                    }
                }
                ConstraintKind::LimitLocation { axes, min, max } => {
                    ui.horizontal(|ui| {
                        ui.label(tr("Axis"));
                        ui.toggle_value(&mut axes[0], "X");
                        ui.toggle_value(&mut axes[1], "Y");
                        ui.toggle_value(&mut axes[2], "Z");
                    });
                    if axes[0] {
                        ui.horizontal(|ui| {
                            ui.label(tr("Min X"));
                            ui.add(egui::DragValue::new(&mut min.x).speed(0.05).suffix(" m"));
                            ui.label(tr("Max X"));
                            ui.add(egui::DragValue::new(&mut max.x).speed(0.05).suffix(" m"));
                        });
                    }
                    if axes[1] {
                        ui.horizontal(|ui| {
                            ui.label(tr("Min Y"));
                            ui.add(egui::DragValue::new(&mut min.y).speed(0.05).suffix(" m"));
                            ui.label(tr("Max Y"));
                            ui.add(egui::DragValue::new(&mut max.y).speed(0.05).suffix(" m"));
                        });
                    }
                    if axes[2] {
                        ui.horizontal(|ui| {
                            ui.label(tr("Min Z"));
                            ui.add(egui::DragValue::new(&mut min.z).speed(0.05).suffix(" m"));
                            ui.label(tr("Max Z"));
                            ui.add(egui::DragValue::new(&mut max.z).speed(0.05).suffix(" m"));
                        });
                    }
                }
                ConstraintKind::LimitRotation {
                    axes,
                    min_deg,
                    max_deg,
                } => {
                    ui.horizontal(|ui| {
                        ui.label(tr("Axis"));
                        ui.toggle_value(&mut axes[0], "X");
                        ui.toggle_value(&mut axes[1], "Y");
                        ui.toggle_value(&mut axes[2], "Z");
                    });
                    if axes[0] {
                        ui.horizontal(|ui| {
                            ui.label(tr("Min X"));
                            ui.add(egui::DragValue::new(&mut min_deg.x).speed(1.0).suffix("°"));
                            ui.label(tr("Max X"));
                            ui.add(egui::DragValue::new(&mut max_deg.x).speed(1.0).suffix("°"));
                        });
                    }
                    if axes[1] {
                        ui.horizontal(|ui| {
                            ui.label(tr("Min Y"));
                            ui.add(egui::DragValue::new(&mut min_deg.y).speed(1.0).suffix("°"));
                            ui.label(tr("Max Y"));
                            ui.add(egui::DragValue::new(&mut max_deg.y).speed(1.0).suffix("°"));
                        });
                    }
                    if axes[2] {
                        ui.horizontal(|ui| {
                            ui.label(tr("Min Z"));
                            ui.add(egui::DragValue::new(&mut min_deg.z).speed(1.0).suffix("°"));
                            ui.label(tr("Max Z"));
                            ui.add(egui::DragValue::new(&mut max_deg.z).speed(1.0).suffix("°"));
                        });
                    }
                }
                ConstraintKind::LimitScale { axes, min, max } => {
                    ui.horizontal(|ui| {
                        ui.label(tr("Axis"));
                        ui.toggle_value(&mut axes[0], "X");
                        ui.toggle_value(&mut axes[1], "Y");
                        ui.toggle_value(&mut axes[2], "Z");
                    });
                    if axes[0] {
                        ui.horizontal(|ui| {
                            ui.label(tr("Min X"));
                            ui.add(egui::DragValue::new(&mut min.x).speed(0.01));
                            ui.label(tr("Max X"));
                            ui.add(egui::DragValue::new(&mut max.x).speed(0.01));
                        });
                    }
                    if axes[1] {
                        ui.horizontal(|ui| {
                            ui.label(tr("Min Y"));
                            ui.add(egui::DragValue::new(&mut min.y).speed(0.01));
                            ui.label(tr("Max Y"));
                            ui.add(egui::DragValue::new(&mut max.y).speed(0.01));
                        });
                    }
                    if axes[2] {
                        ui.horizontal(|ui| {
                            ui.label(tr("Min Z"));
                            ui.add(egui::DragValue::new(&mut min.z).speed(0.01));
                            ui.label(tr("Max Z"));
                            ui.add(egui::DragValue::new(&mut max.z).speed(0.01));
                        });
                    }
                }
                ConstraintKind::KeepVolume { axis } => {
                    ui.horizontal(|ui| {
                        ui.label(tr("Stretch Axis"));
                        for (idx, label) in [(0, "X"), (1, "Y"), (2, "Z")] {
                            if ui.selectable_label(*axis == idx, label).clicked() {
                                *axis = idx;
                            }
                        }
                    });
                }
            }

            ui.add(egui::Slider::new(&mut c.influence, 0.0..=1.0).text(tr("Influence")));
        });
    }

    if let Some(i) = remove_c {
        constraints.remove(i);
    }
    if let Some((a, b)) = swap_c {
        constraints.swap(a, b);
    }

    // ------------------------------------------------------------------ Drivers Section
    ui.add_space(8.0);
    ui.separator();
    ui.heading(RichText::new(format!("f(x) {}", tr("Drivers"))));
    ui.scope(|ui| {
        if ui.button(format!("➕ {}", tr("Add Driver"))).clicked() {
            let mut d = Driver::default();
            for &sel_id in &app.selection {
                if !atlas_core::constraints::would_loop(&app.scene, id, sel_id) {
                    d.source = Some(sel_id);
                    break;
                }
            }
            drivers.push(d);
        }
    });

    if drivers.is_empty() {
        ui.label(
            RichText::new(tr(
                "A property of this object follows another object's property (or time) through a safe formula: x is the other value, t is seconds. E.g. x * 2, sin(t * 3) * 0.2, clamp(x, 0, 1) * 100.",
            ))
            .weak(),
        );
    }

    let mut remove_d = None;

    for (i, d) in drivers.iter_mut().enumerate() {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut d.enabled, "").on_hover_text(tr("Enable"));
                let src_name = d.source.and_then(|sid| app.scene.get(sid)).map(|s| s.name.as_str()).unwrap_or("t");
                let label = format!("{} ← {} · {}", tr(prop_label(&d.prop)), src_name, tr(prop_label(&d.source_prop)));
                if ui.small_button("🗑").on_hover_text(tr("Remove")).clicked() {
                    remove_d = Some(i);
                }
                ui.add(egui::Label::new(RichText::new(label).strong()).truncate());
            });

            if !d.enabled {
                return;
            }

            // Driven property ComboBox
            ui.horizontal(|ui| {
                ui.label(tr("Driven Property"));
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
                ui.label(tr("Source Object"));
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
                                if ui.selectable_label(is_sel, format!("{} {}", other.icon(), other.name)).clicked() {
                                    d.source = Some(other.id);
                                }
                            }
                        }
                    });
            });

            // If source object is chosen: Source property ComboBox
            if d.source.is_some() {
                ui.horizontal(|ui| {
                    ui.label(tr("Source Property"));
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
                ui.label(tr("Formula"));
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
                            .weak()
                            .color(Color32::from_rgb(120, 200, 120)),
                    );
                }
                Err(err) => {
                    ui.label(
                        RichText::new(format!("{}: {err}", tr("Invalid formula")))
                            .color(Color32::from_rgb(230, 90, 90)),
                    );
                }
            }
        });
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
