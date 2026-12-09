//! Window layout: top bar, toolbar, outliner + properties, timeline, status
//! bar and dialogs. Every button uses the same commands as the shortcuts.

use crate::actions::Act;
use crate::app::{App, Confirm, Mode, PropsTab};
use crate::render::Shading;
use crate::tr;
use atlas_core::anim::Interp;
use atlas_core::curve::CurvePreset;
use atlas_core::glam::Vec3;
use atlas_core::i18n::Lang;
use atlas_core::deform::{CastShape, ShrinkMode};
use atlas_core::modifiers::ModKind;
use atlas_core::particles::FxPreset;
use atlas_core::primitives::Primitive;
use atlas_core::scene::*;
use atlas_core::world::{TerrainPreset, WaterPreset};
use eframe::egui::{self, Color32, RichText};

use crate::ui::icons::{self, Icon};
use crate::ui::tokens;
use atlas_core::forces::FieldKind;
use atlas_core::joints::JointKind;

fn keyed_color(ui: &egui::Ui) -> Color32 {
    tokens::of(ui).accent
}

/// Button for a command: translated label + shortcut (emoji-free), greyed if it
/// cannot run now. Returns true if it ran.
pub fn act_button(ui: &mut egui::Ui, app: &mut App, a: Act, menu: bool) -> bool {
    let en = a.enabled(app);
    let active = crate::ux::act_active(app, a);
    let label = tr(a.label());
    let mut b = if menu && active {
        egui::Button::selectable(true, label)
    } else {
        egui::Button::new(label)
    };
    if menu && !crate::ui::shell::is_touch_ui(ui.ctx()) {
        b = b.shortcut_text(a.shortcut_text());
    }
    let r = ui.add_enabled(en, b);
    r.context_menu(|ui| crate::ux::favorite_menu(ui, app, a));
    if r.clicked() {
        a.run(app, ui.ctx());
        if menu {
            ui.close();
        }
        return true;
    }
    false
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    crate::ui::shell::show(app, ui);
    windows(app, &ctx);
}

// ------------------------------------------------------------------ add menu

pub(crate) fn add_menu_items(ui: &mut egui::Ui, app: &mut App) {
    use crate::ui::primitives::hairline_sep;
    use crate::ui::tokens::{self, type_scale};
    use crate::ui::top_bar::{act_menu_row, menu_act_rows};

    let t = tokens::of(ui);
    if app.mode == Mode::Edit && app.active_object().is_some_and(|o| o.armature().is_some()) {
        ui.label(RichText::new(tr("Bone")).size(type_scale::META).color(t.ink_muted));
        menu_act_rows(ui, app, &[Act::AddBone, Act::ExtrudeBone, Act::ParentBone]);
        return;
    }
    ui.label(RichText::new(tr("Mesh")).size(type_scale::META).color(t.ink_muted));
    for p in Primitive::ALL {
        act_menu_row(ui, app, Act::AddPrim(p));
    }
    if app.mode == Mode::Object {
        hairline_sep(ui);
        ui.label(RichText::new(tr("Curve")).size(type_scale::META).color(t.ink_muted));
        for p in CurvePreset::ALL {
            act_menu_row(ui, app, Act::AddCurve(p));
        }
        act_menu_row(ui, app, Act::AddText);
        ui.label(RichText::new(tr("World")).size(type_scale::META).color(t.ink_muted));
        ui.menu_button(RichText::new(tr("Water")).color(t.ink_primary), |ui| {
            for p in WaterPreset::ALL {
                act_menu_row(ui, app, Act::AddWater(p));
            }
        });
        ui.menu_button(RichText::new(tr("Terrain")).color(t.ink_primary), |ui| {
            for p in TerrainPreset::ALL {
                act_menu_row(ui, app, Act::AddTerrain(p));
            }
        });
        hairline_sep(ui);
        ui.label(RichText::new(tr("Light")).size(type_scale::META).color(t.ink_muted));
        menu_act_rows(
            ui,
            app,
            &[
                Act::AddLight(LightKind::Point),
                Act::AddLight(LightKind::Sun),
                Act::AddLight(LightKind::Spot),
            ],
        );
        hairline_sep(ui);
        menu_act_rows(
            ui,
            app,
            &[
                Act::AddCamera,
                Act::AddEmpty,
                Act::AddArmature,
                Act::AddHumanRig,
                Act::AddLattice,
                Act::AddMetaball,
                Act::AddVideoPlane,
                Act::AddInstance,
            ],
        );
        hairline_sep(ui);
        ui.menu_button(RichText::new(tr("Effect")).color(t.ink_primary), |ui| {
            for p in FxPreset::MENU {
                act_menu_row(ui, app, Act::AddEffect(p));
            }
        });
        ui.menu_button(RichText::new(tr("Physics")).color(t.ink_primary), |ui| {
            ui.label(RichText::new(tr("Joint")).size(type_scale::META).color(t.ink_muted));
            for k in JointKind::ALL {
                act_menu_row(ui, app, Act::AddJoint(k));
            }
            hairline_sep(ui);
            ui.label(RichText::new(tr("Force Field")).size(type_scale::META).color(t.ink_muted));
            for k in FieldKind::ALL {
                act_menu_row(ui, app, Act::AddForceField(k));
            }
        });
    }
}

// ------------------------------------------------------------------ sidebar

pub(crate) fn outliner(app: &mut App, ui: &mut egui::Ui) {
    crate::ui_outliner::outliner(app, ui);
}

pub(crate) fn key_slot(o: &Object, props: &[&str], frame: f32) -> crate::ui::primitives::KeySlot {
    let has_curve = props.iter().any(|p| o.action.curves.contains_key(*p));
    let on_frame = props.iter().any(|p| {
        o.action
            .curves
            .get(*p)
            .is_some_and(|c| c.keys.iter().any(|k| (k.frame - frame).abs() < 0.5))
    });
    crate::ui::primitives::KeySlot { on_frame, has_curve }
}

pub(crate) fn keyed_button(ui: &mut egui::Ui, o: &Object, props: &[&str], frame: f32) -> bool {
    let slot = key_slot(o, props, frame);
    crate::ui::primitives::key_diamond_button(ui, slot.on_frame, slot.has_curve)
        .on_hover_text(tr("Insert a keyframe for this property on the current frame"))
        .clicked()
}

pub(crate) fn vec3_row(ui: &mut egui::Ui, label: &str, v: &mut Vec3, speed: f32, suffix: &str) -> bool {
    let t = crate::ui::tokens::of(ui);
    if !label.is_empty() {
        ui.label(RichText::new(tr(label)).color(t.ink_secondary));
    }
    crate::ui::scrub::elastic_vec3(ui, ("vec3_row", label, ui.next_auto_id()), v, speed, suffix, None)
}

pub(crate) fn properties(app: &mut App, ui: &mut egui::Ui) {
    use crate::ui::primitives::{hairline_sep, segmented_bar_full, tab_icon_button};
    use crate::ui::tokens::{self, space, type_scale};

    let t = tokens::of(ui);
    let data_icon = app
        .active_object()
        .map_or(Icon::Sliders, |o| Icon::for_obj_kind(&o.kind));
    let touch = tokens::is_touch(ui);
    let gap = if touch { 2.0 } else { space::XS };
    let avail = ui.available_width().max(200.0);
    let tab_sz = if touch {
        let fit_w = ((avail - gap * 5.0 - 2.0) / 6.0).max(space::ROW_TOUCH);
        egui::vec2(fit_w, space::ROW_TOUCH)
    } else {
        let fit_w = ((avail - gap * 5.0) / 6.0).clamp(32.0, 48.0);
        egui::vec2(fit_w, 32.0)
    };

    ui.add_space(space::XS);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(gap, gap);
        for (tab, icon, name) in [
            (PropsTab::Object, Icon::Mesh, "Object"),
            (PropsTab::Modifiers, Icon::Modifiers, "Modifiers"),
            (PropsTab::Material, Icon::Material, "Material"),
            (PropsTab::Constraints, Icon::Constraints, "Constraints"),
            (PropsTab::Data, data_icon, "Data"),
            (PropsTab::Scene, Icon::World, "Scene"),
        ] {
            let active = app.ui_state.props_tab == tab
                || (tab == PropsTab::Scene && app.ui_state.props_tab == PropsTab::Render);
            if tab_icon_button(ui, icon, active, tab_sz)
                .on_hover_text(tr(name))
                .clicked()
            {
                app.ui_state.props_tab = tab;
            }
        }
    });
    hairline_sep(ui);

    // Explicit 15px active tab heading directly below the icon strip.
    let active_title = match app.ui_state.props_tab {
        PropsTab::Object => tr("Object"),
        PropsTab::Modifiers => tr("Modifiers"),
        PropsTab::Material => tr("Material"),
        PropsTab::Constraints => tr("Constraints"),
        PropsTab::Data => tr("Data"),
        PropsTab::Scene => tr("Scene"),
        PropsTab::Render => tr("Render"),
    };
    ui.label(RichText::new(active_title).font(tokens::font_semibold(type_scale::TITLE)).color(t.ink_primary));

    if matches!(app.ui_state.props_tab, PropsTab::Scene | PropsTab::Render) {
        ui.add_space(space::XS);
        let mut sr_idx = usize::from(app.ui_state.props_tab == PropsTab::Render);
        let labels = [tr("Scene"), tr("Render")];
        if segmented_bar_full(ui, "scene_render_switch", &labels, &mut sr_idx, tokens::row_height(ui)) {
            app.ui_state.props_tab = if sr_idx == 1 { PropsTab::Render } else { PropsTab::Scene };
        }
    }
    ui.add_space(space::XS);

    egui::ScrollArea::vertical()
        .id_salt("inspector_props_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| properties_body(app, ui));
}

/// Render the body of the active `PropsTab` (reused directly by the Portrait Deep Sheet
/// without duplicating the 6-icon tab header).
pub(crate) fn properties_body(app: &mut App, ui: &mut egui::Ui) {
    let t = crate::ui::tokens::of(ui);
    match app.ui_state.props_tab {
        PropsTab::Scene => scene_props(app, ui),
        PropsTab::Render => render_props(app, ui),
        tab => {
            let Some(id) = app.active() else {
                ui.label(RichText::new(tr("Select an object to see its properties.")).color(t.ink_muted));
                return;
            };
            match tab {
                PropsTab::Object => object_props(app, ui, id),
                PropsTab::Modifiers => modifier_props(app, ui, id),
                PropsTab::Constraints => crate::ui_constraints::constraint_props(app, ui, id),
                PropsTab::Material => material_props(app, ui, id),
                _ => data_props(app, ui, id),
            }
        }
    }
}

fn object_props(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    use crate::ui::primitives::{
        disclosure, hairline_sep, pill_toggle_button, prop_row, secondary_button, toggle_row,
        well_text_edit,
    };
    use crate::ui::scrub::elastic_vec3;
    use crate::ui::tokens::{self, space, type_scale};

    let t = tokens::of(ui);
    let frame = app.frame.round();
    let Some(o) = app.scene.get(id).cloned() else { return };
    let row_h = tokens::row_height(ui);

    // 1. Object Header: vector ObjKind icon + vertically centered recessed Name well + muted kind subtitle.
    ui.horizontal(|ui| {
        let (ic_slot, _) = ui.allocate_exact_size(egui::Vec2::new(18.0, row_h), egui::Sense::hover());
        let ic_rect = egui::Rect::from_center_size(ic_slot.center(), egui::Vec2::splat(16.0));
        icons::paint(ui.painter(), ic_rect, Icon::for_obj_kind(&o.kind), t.accent);
        let name_id = ui.make_persistent_id(("obj_name_edit", id));
        let mut name_buf = ui
            .data_mut(|d| d.get_temp::<String>(name_id))
            .filter(|_| ui.memory(|m| m.has_focus(name_id)))
            .unwrap_or_else(|| o.name.clone());
        let w = (ui.available_width() - space::XS).max(80.0);
        let r = well_text_edit(ui, name_id, &mut name_buf, "", w);
        if r.has_focus() {
            ui.data_mut(|d| d.insert_temp(name_id, name_buf.clone()));
        }
        if (r.lost_focus() || ui.input(|i| i.key_pressed(egui::Key::Enter))) && name_buf.trim() != o.name {
            let trimmed = name_buf.trim();
            if !trimmed.is_empty() {
                let unique = app.scene.unique_name(trimmed);
                if let Some(target_obj) = app.scene.get_mut(id) {
                    target_obj.name = unique;
                }
                app.label("Rename");
            }
            ui.data_mut(|d| d.remove::<String>(name_id));
        }
    });
    ui.label(RichText::new(tr(o.kind_name())).size(type_scale::META).color(t.ink_muted));
    ui.add_space(space::SM);

    // 2. Transform FIRST (always immediately visible above the fold).
    let mut obj = o.clone();
    let mut key: Option<&[&str]> = None;
    let key_tip = tr("Insert a keyframe for this property on the current frame");

    ui.label(RichText::new(tr("Location")).color(t.ink_secondary));
    if prop_row(ui, Some(key_slot(&o, &KEY_LOC, frame)), key_tip, |ui, w| {
        elastic_vec3(ui, ("xf_loc", id), &mut obj.location, 0.05, " m", Some(w));
    }) {
        key = Some(&KEY_LOC);
    }

    ui.add_space(space::XS);
    ui.label(RichText::new(tr("Rotation")).color(t.ink_secondary));
    if prop_row(ui, Some(key_slot(&o, &KEY_ROT, frame)), key_tip, |ui, w| {
        elastic_vec3(ui, ("xf_rot", id), &mut obj.rotation, 1.0, "\u{00B0}", Some(w));
    }) {
        key = Some(&KEY_ROT);
    }

    ui.add_space(space::XS);
    ui.label(RichText::new(tr("Scale")).color(t.ink_secondary));
    if prop_row(ui, Some(key_slot(&o, &KEY_SCALE, frame)), key_tip, |ui, w| {
        elastic_vec3(ui, ("xf_scl", id), &mut obj.scale, 0.01, "", Some(w));
    }) {
        key = Some(&KEY_SCALE);
    }

    ui.add_space(space::SM);
    let is_touch = crate::ui::shell::is_touch_ui(ui.ctx());
    ui.horizontal_wrapped(|ui| {
        let kf_btn = secondary_button(ui, Some(Icon::Diamond), tr("Insert Keyframe"), egui::Vec2::ZERO);
        let kf_btn = if is_touch { kf_btn } else { kf_btn.on_hover_text("I") };
        if kf_btn.clicked() {
            app.insert_key();
        }
        if secondary_button(ui, Some(Icon::Reset), tr("Reset"), egui::Vec2::ZERO)
            .on_hover_text(tr("Clear location, rotation and scale"))
            .clicked()
        {
            if let Some(target_obj) = app.scene.get_mut(id) {
                target_obj.location = Vec3::ZERO;
                target_obj.rotation = Vec3::ZERO;
                target_obj.scale = Vec3::ONE;
            }
            app.label("Reset Transform");
        }
        let isolated = !app.scene.isolated_hidden.is_empty();
        let iso_btn = pill_toggle_button(ui, Some(Icon::Eye), tr("Isolate"), isolated, egui::Vec2::new(0.0, row_h));
        let iso_btn = if is_touch { iso_btn } else { iso_btn.on_hover_text("/") };
        if iso_btn.clicked() {
            Act::IsolateToggle.run(app, ui.ctx());
        }
    });

    if matches!(o.kind, ObjKind::Mesh(_) | ObjKind::Curve(_)) {
        ui.add_space(space::XS);
        disclosure(ui, ("xf_apply_origin", id), tr("Apply & Origin"), false, None, |ui| {
            ui.label(RichText::new(tr("Apply Transforms")).size(type_scale::META).color(t.ink_muted));
            ui.horizontal_wrapped(|ui| {
                for a in [Act::ApplyLocation, Act::ApplyRotation, Act::ApplyScale, Act::ApplyAllTransforms] {
                    if secondary_button(ui, None, tr(a.label()), egui::Vec2::ZERO).clicked() {
                        a.run(app, ui.ctx());
                    }
                }
            });
            ui.add_space(space::XS);
            ui.label(RichText::new(tr("Set Origin")).size(type_scale::META).color(t.ink_muted));
            ui.horizontal_wrapped(|ui| {
                for a in [Act::OriginToGeometry, Act::OriginToBottom, Act::OriginToCursor] {
                    if secondary_button(ui, None, tr(a.label()), egui::Vec2::ZERO).clicked() {
                        a.run(app, ui.ctx());
                    }
                }
            });
        });
    }

    hairline_sep(ui);

    // 3. Object Opacity, Shadows, Parent, Visibility.
    crate::ui_material::opacity_ui(app, ui, id);
    ui.add_space(space::XS);
    toggle_row(ui, tr("Cast shadows"), &mut obj.cast_shadow);
    toggle_row(ui, tr("Receive shadows"), &mut obj.receive_shadow);

    let xform_changed = obj.location != o.location || obj.rotation != o.rotation || obj.scale != o.scale;
    let shadow_changed = obj.cast_shadow != o.cast_shadow || obj.receive_shadow != o.receive_shadow;
    if xform_changed || shadow_changed {
        if let Some(target_obj) = app.scene.get_mut(id) {
            target_obj.location = obj.location;
            target_obj.rotation = obj.rotation;
            target_obj.scale = obj.scale;
            target_obj.cast_shadow = obj.cast_shadow;
            target_obj.receive_shadow = obj.receive_shadow;
        }
        app.label(if xform_changed { "Transform" } else { "Shadows" });
        if xform_changed && app.auto_key {
            app.key_property(id, &KEY_LOC);
            app.key_property(id, &KEY_ROT);
            app.key_property(id, &KEY_SCALE);
        }
    }
    if let Some(k) = key {
        app.key_property(id, k);
    }

    ui.add_space(space::XS);
    // Parent picker.
    let parent_name = o
        .parent
        .and_then(|p| app.scene.get(p))
        .map(|p| p.name.clone())
        .unwrap_or_else(|| tr("None").to_string());
    let mut new_parent: Option<Option<ObjId>> = None;
    ui.horizontal(|ui| {
        ui.label(RichText::new(tr("Parent")).color(t.ink_secondary));
        let combo_w = (ui.available_width() - space::XS).max(100.0);
        egui::ComboBox::from_id_salt(("parent", id))
            .width(combo_w)
            .selected_text(parent_name)
            .show_ui(ui, |ui| {
                if ui.selectable_label(o.parent.is_none(), tr("None")).clicked() {
                    new_parent = Some(None);
                }
                for c in &app.scene.objects {
                    if c.id != id
                        && !app.scene.is_ancestor(id, c.id)
                        && ui.selectable_label(o.parent == Some(c.id), &c.name).clicked()
                    {
                        new_parent = Some(Some(c.id));
                    }
                }
            });
    });
    if let Some(p) = new_parent {
        app.scene.set_parent(id, p);
        app.label("Parent");
    }

    ui.add_space(space::XS);
    let mut vis = (o.visible, o.render, o.locked);
    ui.horizontal_wrapped(|ui| {
        if pill_toggle_button(ui, Some(if vis.0 { Icon::Eye } else { Icon::EyeOff }), tr("Visible"), vis.0, egui::Vec2::new(0.0, row_h)).clicked() {
            vis.0 = !vis.0;
        }
        if pill_toggle_button(ui, Some(Icon::RenderCam), tr("In renders"), vis.1, egui::Vec2::new(0.0, row_h)).clicked() {
            vis.1 = !vis.1;
        }
        if pill_toggle_button(ui, Some(if vis.2 { Icon::Lock } else { Icon::Unlock }), tr("Locked"), vis.2, egui::Vec2::new(0.0, row_h)).clicked() {
            vis.2 = !vis.2;
        }
    });
    if vis != (o.visible, o.render, o.locked) {
        if let Some(target_obj) = app.scene.get_mut(id) {
            (target_obj.visible, target_obj.render, target_obj.locked) = vis;
        }
        app.label("Visibility");
    }

    if !o.action.is_empty() {
        hairline_sep(ui);
        ui.horizontal(|ui| {
            let (dr, _) = ui.allocate_exact_size(egui::Vec2::splat(13.0), egui::Sense::hover());
            icons::paint(ui.painter(), dr, Icon::Diamond, keyed_color(ui));
            ui.label(RichText::new(format!("{}: {}", tr("Animated properties"), o.action.curves.len())).color(keyed_color(ui)));
        });
        let mut interp = None;
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("Set all keys to")).color(t.ink_secondary));
            egui::ComboBox::from_id_salt(("interp_all", id)).selected_text("...").show_ui(ui, |ui| {
                for i in Interp::ALL {
                    if ui.button(tr(i.name())).clicked() {
                        interp = Some(i);
                    }
                }
            });
        });
        if let Some(i) = interp {
            if let Some(target_obj) = app.scene.get_mut(id) {
                target_obj.action.set_interp_all(i);
            }
            app.label("Interpolation");
        }
    }

    // 4. Specialized sections collapsed by default unless active on this object.
    if o.has_surface() || o.sim.secondary_collider.is_some() {
        let phys_active = o.physics != atlas_core::physics::BodyKind::None
            || o.sim.soft.is_some()
            || o.sim.fluid.is_some()
            || o.sim.cloth.is_some()
            || o.sim.secondary_collider.is_some()
            || o.sim.cache.is_some();
        let phys_badge = if phys_active { Some(tr("Active")) } else { None };
        disclosure(ui, ("phys_sim", id), tr("Physics & Simulation"), phys_active, phys_badge, |ui| {
            crate::ui_fx::physics_props(app, ui, id);
            crate::ui_sim::mesh_props(app, ui, id);
            crate::ui_sim::secondary_props(app, ui, id);
        });
    }
    crate::ui_cinema::cinema_props(app, ui, id);
    crate::ui_attachments::props(app, ui, id);
    crate::ui_nla::props(app, ui, id);

    hairline_sep(ui);
    ui.horizontal_wrapped(|ui| {
        if secondary_button(ui, Some(Icon::Constraints), &format!("{}: {}", tr("Constraints"), o.constraints.len()), egui::Vec2::ZERO).clicked() {
            app.ui_state.props_tab = PropsTab::Constraints;
        }
        if secondary_button(ui, Some(Icon::Sliders), &format!("{}: {}", tr("Drivers"), o.drivers.len()), egui::Vec2::ZERO).clicked() {
            app.ui_state.props_tab = PropsTab::Constraints;
        }
    });
}

fn modifier_axis(ui: &mut egui::Ui, axis: &mut usize) {
    ui.horizontal(|ui| {
        for (i, name) in ["X", "Y", "Z"].iter().enumerate() {
            ui.selectable_value(axis, i, *name);
        }
    });
}

fn modifier_target(app: &App, ui: &mut egui::Ui, owner: ObjId, index: usize, target: &mut Option<ObjId>) {
    let label = target
        .and_then(|id| app.scene.get(id))
        .map(|o| o.name.clone())
        .unwrap_or_else(|| tr("None").to_string());
    egui::ComboBox::from_id_salt(("modifier_target", index)).selected_text(label).show_ui(ui, |ui| {
        ui.selectable_value(target, None, tr("None"));
        for o in &app.scene.objects {
            if o.id != owner && o.mesh().is_some() {
                ui.selectable_value(target, Some(o.id), &o.name);
            }
        }
    });
}

/// Drop-down to pick the object a modifier works with.
fn target_combo(ui: &mut egui::Ui, salt: (&str, usize), target: &mut Option<ObjId>, choices: &[&(ObjId, String, bool)]) {
    let name = target
        .and_then(|t| choices.iter().find(|c| c.0 == t))
        .map(|c| c.1.clone())
        .unwrap_or_else(|| tr("(none)").to_string());
    ui.horizontal(|ui| {
        ui.label(tr("Object"));
        egui::ComboBox::from_id_salt(salt).selected_text(name).show_ui(ui, |ui| {
            ui.selectable_value(target, None, tr("(none)"));
            for c in choices {
                ui.selectable_value(target, Some(c.0), &c.1);
            }
        });
    });
}

fn modifier_props(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    use crate::ui::primitives::{disclosure, icon_button, menu_row, secondary_button, show_card, toggle_row};
    use crate::ui::scrub::{elastic_scrub, elastic_scrub_u32};
    use crate::ui::tokens::{self, space, type_scale};

    let t = tokens::of(ui);
    let row_h = tokens::row_height(ui);
    let Some(o) = app.scene.get(id) else { return };
    if !o.has_surface() {
        ui.label(RichText::new(tr("Modifiers work on mesh, curve and text objects.")).color(t.ink_muted));
        return;
    }
    // Curves and text keep their stack live; only meshes bake one modifier.
    let can_apply = o.mesh().is_some();
    let mut mods = o.modifiers.clone();
    let base_corners: usize = o.mesh().map_or(0, |m| m.faces.iter().map(Vec::len).sum());
    let original_tris = o.mesh().map_or(0, |m| m.tri_count());
    let mut reduction = o.reduction * 100.0;
    let eval_tris = app.eval(id).map_or(original_tris, |(mesh, _)| mesh.tri_count());

    // Header: + Add Modifier menu + Add FX + tabular triangle count readout.
    let is_touch = crate::ui::shell::is_touch_ui(ui.ctx());
    ui.horizontal_wrapped(|ui| {
        if is_touch {
            if secondary_button(ui, Some(Icon::Plus), tr("Add Modifier"), egui::Vec2::new(0.0, row_h))
                .clicked()
            {
                crate::ui::mobile_menu::toggle(
                    ui.ctx(),
                    crate::ui::mobile_menu::MenuKind::AddModifier(id),
                );
            }
        } else {
            ui.menu_button(RichText::new(format!("+ {}", tr("Add Modifier"))).color(t.ink_primary), |ui| {
                const GROUPS: [(&str, &[&str]); 2] = [
                    ("Generate", &["Subdivision Surface", "Mirror", "Array", "Solidify", "Screw", "Wireframe", "Skin", "Bevel", "Triangulate", "Boolean", "Decimate", "Weld"]),
                    ("Deform", &["Smooth", "Displace", "Wave", "Twist", "Bend", "Taper", "Lattice", "Shrinkwrap", "Hook", "Cast", "Curve"]),
                ];
                for (group, names) in GROUPS {
                    ui.menu_button(tr(group), |ui| {
                        for name in names {
                            let Some(index) = ModKind::TEMPLATES.iter().position(|tpl| tpl.0 == *name) else { continue };
                            if ui.button(tr(name)).clicked() {
                                Act::AddModifier(index).run(app, ui.ctx());
                                mods = app.scene.get(id).unwrap().modifiers.clone();
                                ui.close();
                            }
                        }
                    });
                }
            });
        }
        crate::ui::fx_rack::add_fx_popover_button(
            app,
            ui,
            "mod_tab_add_fx",
            atlas_core::fx_macro::FxCategory::Geometry,
        );
        let tri_txt = if eval_tris != original_tris {
            format!("{original_tris} -> {eval_tris} {}", tr("tris"))
        } else {
            format!("{original_tris} {}", tr("tris"))
        };
        ui.label(RichText::new(tri_txt).font(egui::FontId::monospace(type_scale::META)).color(t.ink_muted));
    });

    ui.add_space(space::XS);
    crate::ui::fx_rack::object_fx_rack(app, ui, id);
    let cands: Vec<(ObjId, String, bool)> = app
        .scene
        .objects
        .iter()
        .filter(|c| c.id != id)
        .map(|c| (c.id, c.name.clone(), matches!(c.kind, ObjKind::Mesh(_))))
        .collect();
    let has_fx = app.scene.get(id).is_some_and(|o| !o.fx_rack.is_empty());
    if mods.is_empty() && !has_fx {
        ui.label(RichText::new(tr("Modifiers change the shape without destroying it: try Subdivision Surface or Mirror.")).color(t.ink_muted));
    }

    let mut remove = None;
    let mut swap = None;
    let mut open_nodes = false;
    let mut apply = None;
    let n = mods.len();
    for (i, m) in mods.iter_mut().enumerate() {
        show_card(ui, &t, |ui| {
            let touch = tokens::is_touch(ui);
            let btn_w = if touch { 36.0 } else { 24.0 };
            let btn_sz = egui::Vec2::new(btn_w, row_h);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    // Blender-style compact More (...) menu holding Apply + Remove so full
                    // modifier names ("Subdivision Surface" / "Superficie de subdivision") never truncate.
                    let more_btn = icon_button(ui, Some(Icon::More), "", false, btn_sz)
                        .on_hover_text(tr("More"));
                    egui::Popup::menu(&more_btn).show(|ui| {
                        ui.set_min_width(156.0);
                        if can_apply
                            && menu_row(ui, Some(Icon::Check), tr("Apply"), "", false, true)
                                .on_hover_text(tr("Make this change permanent"))
                                .clicked()
                        {
                            apply = Some(i);
                            ui.close();
                        }
                        if menu_row(ui, Some(Icon::Trash), tr("Remove"), "", false, true).clicked() {
                            remove = Some(i);
                            ui.close();
                        }
                    });
                    ui.add_enabled_ui(i + 1 < n, |ui| {
                        if icon_button(ui, Some(Icon::ChevronDown), "", false, btn_sz).on_hover_text(tr("Move down")).clicked() {
                            swap = Some((i, i + 1));
                        }
                    });
                    ui.add_enabled_ui(i > 0, |ui| {
                        if icon_button(ui, Some(Icon::ChevronUp), "", false, btn_sz).on_hover_text(tr("Move up")).clicked() {
                            swap = Some((i, i - 1));
                        }
                    });
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.checkbox(&mut m.enabled, "").on_hover_text(tr("Enable"));
                        ui.add(egui::Label::new(RichText::new(tr(m.kind.name())).color(t.ink_primary)).truncate());
                    });
                });
            });
            ui.add_space(space::XS);
            match &mut m.kind {
                ModKind::Subdivision { levels, render_levels } => {
                    use atlas_core::modifiers::MAX_SUBDIV_LEVEL;
                    elastic_scrub_u32(ui, ("mod_subdiv_v", id, i), tr("Levels (view)"), levels, 0, MAX_SUBDIV_LEVEL, "")
                        .on_hover_text(tr("Subdivision level shown while you work"));
                    let mut separate = render_levels.is_some();
                    if toggle_row(ui, tr("Different level for renders"), &mut separate)
                        .on_hover_text(tr("Use more levels for final renders and exports than in the view"))
                        .changed()
                    {
                        *render_levels = separate.then_some((*levels + 1).min(MAX_SUBDIV_LEVEL));
                    }
                    if let Some(r) = render_levels {
                        elastic_scrub_u32(ui, ("mod_subdiv_r", id, i), tr("Levels (render)"), r, 0, MAX_SUBDIV_LEVEL, "");
                    }
                    let limit = app.perf().subdiv_faces;
                    let shown = atlas_core::modifiers::limited_levels_for(base_corners, *levels, limit);
                    if shown < *levels {
                        ui.horizontal(|ui| {
                            let (wr, _) = ui.allocate_exact_size(egui::Vec2::splat(14.0), egui::Sense::hover());
                            icons::paint(ui.painter(), wr, Icon::Warning, t.warn);
                            ui.label(
                                RichText::new(format!("{} {shown} ({} {limit})", tr("The view shows level"), tr("face limit")))
                                    .size(type_scale::META)
                                    .color(t.warn),
                            )
                            .on_hover_text(tr("Renders and Apply use the full level; the view is limited to keep Atlas fast"));
                        });
                    }
                }
                ModKind::Mirror { axis, merge } => {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(tr("Axis")).color(t.ink_secondary));
                        ui.toggle_value(&mut axis[0], "X");
                        ui.toggle_value(&mut axis[1], "Y");
                        ui.toggle_value(&mut axis[2], "Z");
                    });
                    toggle_row(ui, tr("Merge center"), merge);
                }
                ModKind::Array { count, offset } => {
                    elastic_scrub_u32(ui, ("mod_arr_c", id, i), tr("Count"), count, 1, 50, "");
                    vec3_row(ui, "Offset", offset, 0.05, " m");
                }
                ModKind::Solidify { thickness } => {
                    elastic_scrub(ui, ("mod_solidify", id, i), tr("Thickness"), thickness, -1.0, 1.0, 0.01, " m", false);
                }
                ModKind::Smooth { factor, iterations } => {
                    elastic_scrub(ui, ("mod_smooth_f", id, i), tr("Factor"), factor, 0.0, 1.0, 0.02, "", false);
                    elastic_scrub_u32(ui, ("mod_smooth_i", id, i), tr("Repeat"), iterations, 1, 30, "");
                }
                ModKind::Displace { strength, scale, seed } => {
                    elastic_scrub(ui, ("mod_disp_s", id, i), tr("Strength"), strength, -2.0, 2.0, 0.02, "", false);
                    elastic_scrub(ui, ("mod_disp_sc", id, i), tr("Noise size"), scale, 0.1, 10.0, 0.1, "", false);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(tr("Seed")).color(t.ink_secondary));
                        ui.add(egui::DragValue::new(seed).update_while_editing(false));
                    });
                }
                ModKind::Wave { height, width, speed } => {
                    elastic_scrub(ui, ("mod_wave_h", id, i), tr("Height"), height, 0.0, 2.0, 0.02, "", false);
                    elastic_scrub(ui, ("mod_wave_w", id, i), tr("Width"), width, 0.1, 10.0, 0.1, "", false);
                    elastic_scrub(ui, ("mod_wave_sp", id, i), tr("Speed"), speed, -2.0, 2.0, 0.05, "", false);
                }
                ModKind::Twist { angle_deg } => {
                    elastic_scrub(ui, ("mod_twist", id, i), tr("Angle"), angle_deg, -720.0, 720.0, 1.0, " deg", false);
                }
                ModKind::Bend { axis, angle_deg } => {
                    modifier_axis(ui, axis);
                    elastic_scrub(ui, ("mod_bend", id, i), tr("Angle"), angle_deg, -360.0, 360.0, 1.0, " deg", false);
                }
                ModKind::Taper { axis, factor } => {
                    modifier_axis(ui, axis);
                    elastic_scrub(ui, ("mod_taper", id, i), tr("Factor"), factor, -1.0, 3.0, 0.02, "", false);
                }
                ModKind::Weld { distance } => {
                    elastic_scrub(ui, ("mod_weld", id, i), tr("Distance"), distance, 0.0001, 1.0, 0.005, " m", false);
                }
                ModKind::Decimate { ratio } => {
                    elastic_scrub(ui, ("mod_decimate", id, i), tr("Ratio"), ratio, 0.01, 1.0, 0.01, "", false);
                }
                ModKind::Boolean { target, op } => {
                    egui::ComboBox::from_id_salt(("boolean_op", i)).selected_text(tr(op.name())).show_ui(ui, |ui| {
                        for value in atlas_core::csg::BooleanOp::ALL {
                            ui.selectable_value(op, value, tr(value.name()));
                        }
                    });
                    modifier_target(app, ui, id, i, target);
                }
                ModKind::Curve { target, axis } => {
                    modifier_axis(ui, axis);
                    modifier_target(app, ui, id, i, target);
                    ui.label(RichText::new(tr("Path follows target vertices in order; no target uses the default curve.")).color(t.ink_muted).small());
                }
                ModKind::Triangulate => {}
                ModKind::Lattice { target, strength } => {
                    let lattices: Vec<_> = cands
                        .iter()
                        .filter(|c| app.scene.get(c.0).is_some_and(|o| matches!(o.kind, ObjKind::Lattice(_))))
                        .collect();
                    target_combo(ui, ("lat", i), target, &lattices);
                    if target.is_none() {
                        ui.label(RichText::new(tr("Add a lattice with Add > Lattice, then pick it here.")).color(t.ink_muted).small());
                    }
                    elastic_scrub(ui, ("mod_lat_s", id, i), tr("Strength"), strength, 0.0, 1.0, 0.02, "", false);
                }
                ModKind::Shrinkwrap { target, mode, offset } => {
                    let meshes: Vec<_> = cands.iter().filter(|c| c.2).collect();
                    target_combo(ui, ("shr", i), target, &meshes);
                    ui.horizontal(|ui| {
                        ui.selectable_value(mode, ShrinkMode::Nearest, tr("Nearest surface"))
                            .on_hover_text(tr("Move each point to the closest spot of the target"));
                        ui.selectable_value(mode, ShrinkMode::Project, tr("Project"))
                            .on_hover_text(tr("Move each point along its normal until it hits the target"));
                    });
                    elastic_scrub(ui, ("mod_shr_off", id, i), tr("Offset"), offset, -2.0, 2.0, 0.02, " m", false);
                }
                ModKind::Hook { target, rest, radius, strength } => {
                    let before = *target;
                    target_combo(ui, ("hook", i), target, &cands.iter().collect::<Vec<_>>());
                    if *target != before {
                        *rest = target.map(|tid| app.scene.world_matrix(tid));
                    }
                    if target.is_none() {
                        ui.label(RichText::new(tr("Pick an empty and move it to pull the points near it.")).color(t.ink_muted).small());
                    } else if secondary_button(ui, Some(Icon::Reset), tr("Reset hook position"), egui::Vec2::ZERO)
                        .on_hover_text(tr("Use the current place of the target as the rest position"))
                        .clicked()
                    {
                        *rest = target.map(|tid| app.scene.world_matrix(tid));
                    }
                    elastic_scrub(ui, ("mod_hook_r", id, i), tr("Radius"), radius, 0.0, 10.0, 0.1, " m", false)
                        .on_hover_text(tr("0 = every point"));
                    elastic_scrub(ui, ("mod_hook_s", id, i), tr("Strength"), strength, 0.0, 1.0, 0.02, "", false);
                }
                ModKind::Cast { shape, factor, radius } => {
                    ui.horizontal(|ui| {
                        ui.selectable_value(shape, CastShape::Sphere, tr("Sphere"));
                        ui.selectable_value(shape, CastShape::Cylinder, tr("Cylinder"));
                        ui.selectable_value(shape, CastShape::Cube, tr("Cube"));
                    });
                    elastic_scrub(ui, ("mod_cast_f", id, i), tr("Factor"), factor, -1.0, 2.0, 0.02, "", false);
                    elastic_scrub(ui, ("mod_cast_r", id, i), tr("Radius"), radius, 0.0, 10.0, 0.1, " m", false)
                        .on_hover_text(tr("0 = automatic"));
                }
                ModKind::Screw { angle_deg, offset, steps, iterations } => {
                    elastic_scrub(ui, ("mod_screw_a", id, i), tr("Angle"), angle_deg, -720.0, 720.0, 1.0, " deg", false);
                    elastic_scrub(ui, ("mod_screw_o", id, i), tr("Screw"), offset, -5.0, 5.0, 0.05, " m", false);
                    elastic_scrub_u32(ui, ("mod_screw_st", id, i), tr("Steps"), steps, 3, 64, "");
                    elastic_scrub_u32(ui, ("mod_screw_it", id, i), tr("Turns"), iterations, 1, 8, "");
                }
                ModKind::Wireframe { thickness, depth } => {
                    elastic_scrub(ui, ("mod_wire_t", id, i), tr("Thickness"), thickness, 0.001, 1.0, 0.005, " m", false);
                    elastic_scrub(ui, ("mod_wire_d", id, i), tr("Depth"), depth, 0.0, 1.0, 0.02, "", false);
                }
                ModKind::Skin { radius } => {
                    elastic_scrub(ui, ("mod_skin_r", id, i), tr("Radius"), radius, 0.01, 1.0, 0.01, " m", false);
                }
                ModKind::Bevel { width, segments, profile } => {
                    elastic_scrub(ui, ("mod_bevel_w", id, i), tr("Width"), width, 0.0, 1.0, 0.01, " m", false);
                    elastic_scrub_u32(ui, ("mod_bevel_s", id, i), tr("Segments"), segments, 1, 8, "");
                    elastic_scrub(ui, ("mod_bevel_p", id, i), tr("Profile"), profile, 0.0, 1.0, 0.02, "", false);
                    bevel_profile_preview(ui, (*segments).clamp(1, 8), (*profile).clamp(0.0, 1.0));
                }
                ModKind::Nodes { graph } => {
                    ui.label(
                        RichText::new(format!("{} {} / {} {}", graph.nodes.len(), tr("nodes"), graph.links.len(), tr("links")))
                            .size(type_scale::META)
                            .color(t.ink_muted),
                    );
                    if secondary_button(ui, Some(Icon::Nodes), tr("Edit Nodes"), egui::Vec2::ZERO).clicked() {
                        open_nodes = true;
                    }
                }
            }
        });
        ui.add_space(space::XS);
    }

    // Collapsed Quick Decimate disclosure below active modifiers (auto-open if reduction > 0).
    let dec_active = reduction > 0.01;
    let dec_badge = if dec_active { Some(format!("{:.0}%", reduction.round())) } else { None };
    let mut reduction_changed = false;
    disclosure(ui, ("quick_decimate", id), tr("Quick Decimate"), dec_active, dec_badge.as_deref(), |ui| {
        reduction_changed = elastic_scrub(ui, ("mod_reduce", id), tr("Reduce polygons"), &mut reduction, 0.0, 95.0, 1.0, " %", false).changed();
        ui.label(
            RichText::new(format!("{}: {}  |  {}: {}", tr("Original triangles"), original_tris, tr("Result triangles"), eval_tris))
                .font(egui::FontId::monospace(type_scale::META))
                .color(t.ink_muted),
        );
        ui.label(RichText::new(tr("0% restores the original mesh")).size(type_scale::META).color(t.ink_muted));
    });

    if let Some(i) = remove {
        mods.remove(i);
    }
    if open_nodes {
        crate::ui_nodes::open_geometry(app);
    }
    if let Some((a, b)) = swap {
        mods.swap(a, b);
    }
    let mut baked = None;
    if let Some(i) = apply {
        baked = app.scene.evaluate_modifiers(id, &mods[..=i], app.frame);
        mods.drain(..=i);
    }
    if reduction_changed {
        if let Some(target_obj) = app.scene.get_mut(id) {
            target_obj.reduction = reduction / 100.0;
        }
        app.label("Reduce polygons");
    }
    let o = app.scene.get_mut(id).unwrap();
    if let Some(m) = baked {
        o.kind = ObjKind::Mesh(atlas_core::mesh::MeshRef::new(m));
        o.modifiers = mods;
        o.reduction = 0.0;
        app.label("Apply Modifier");
    } else if o.modifiers != mods {
        o.modifiers = mods;
        app.label("Modifier");
    }
}

/// Compact 44px machined inline bevel profile preview widget showing the live
/// concave-to-convex superellipse profile curve and segment subdivisions.
fn bevel_profile_preview(ui: &mut egui::Ui, segments: u32, profile: f32) {
    use crate::ui::primitives::paint_recessed_well;
    use crate::ui::tokens::{self, radius};
    use eframe::egui::{CornerRadius, Pos2, Sense, Shape, Stroke, Vec2};

    let t = tokens::of(ui);
    let w = ui.available_width().max(110.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 44.0), Sense::hover());
    paint_recessed_well(
        ui.painter(),
        rect,
        CornerRadius::same(radius::CTRL),
        t.bg_well,
        t.hairline,
        &t,
    );

    let pad_x = 12.0;
    let pad_y = 7.0;
    let inner = rect.shrink2(Vec2::new(pad_x, pad_y));
    let span = inner.width().min(inner.height() * 2.2).max(20.0);
    let cx = inner.center().x;
    let x0 = cx - span * 0.5;
    let x1 = cx + span * 0.5;
    let y_top = inner.top();
    let y_bot = inner.bottom();

    // Reference original sharp corner (top-left -> top-right -> bottom-right)
    let p0 = Pos2::new(x0, y_top);
    let apex = Pos2::new(x1, y_top);
    let p1 = Pos2::new(x1, y_bot);
    let guide_col = t.hairline;
    ui.painter().line_segment([p0, apex], Stroke::new(1.0, guide_col));
    ui.painter().line_segment([apex, p1], Stroke::new(1.0, guide_col));

    // Superellipse blend matching `mesh_tools::profile_weights`
    let eval_pt = |u: f32| -> Pos2 {
        let (a, b) = if u <= 0.0 {
            (1.0, 0.0)
        } else if u >= 1.0 {
            (0.0, 1.0)
        } else if profile >= 0.999 {
            if u <= 0.5 {
                (1.0 - 2.0 * u, 0.0)
            } else {
                (0.0, 2.0 * u - 1.0)
            }
        } else {
            let exp = if profile >= 0.25 {
                -profile.log2()
            } else {
                2.0 + ((0.25 - profile) / 0.25) * 1.543
            };
            let (s, c) = (u * std::f32::consts::FRAC_PI_2).sin_cos();
            (1.0 - s.max(0.0).powf(exp), 1.0 - c.max(0.0).powf(exp))
        };
        Pos2::new(
            apex.x + (p0.x - apex.x) * a + (p1.x - apex.x) * b,
            apex.y + (p0.y - apex.y) * a + (p1.y - apex.y) * b,
        )
    };

    // Smooth reference curve in faint accent
    let smooth_pts: Vec<Pos2> = (0..=24).map(|k| eval_pt(k as f32 / 24.0)).collect();
    ui.painter().add(Shape::line(
        smooth_pts,
        Stroke::new(1.0, t.accent.gamma_multiply(0.35)),
    ));

    // Actual segmented polyline + segment vertices
    let segs = segments.clamp(1, 8) as usize;
    let seg_pts: Vec<Pos2> = (0..=segs).map(|k| eval_pt(k as f32 / segs as f32)).collect();
    ui.painter().add(Shape::line(seg_pts.clone(), Stroke::new(2.0, t.accent)));
    for pt in &seg_pts {
        ui.painter().circle_filled(*pt, 2.2, t.ink_primary);
    }
}

pub(crate) const MATERIAL_PRESETS: [(&str, [f32; 4], f32, f32, f32); 8] = [
    ("Plastic", [0.8, 0.1, 0.1, 1.0], 0.0, 0.35, 0.0),
    ("Clay", [0.65, 0.55, 0.48, 1.0], 0.0, 0.9, 0.0),
    ("Metal", [0.75, 0.75, 0.78, 1.0], 1.0, 0.25, 0.0),
    ("Gold", [1.0, 0.71, 0.29, 1.0], 1.0, 0.2, 0.0),
    ("Rubber", [0.05, 0.05, 0.05, 1.0], 0.0, 0.95, 0.0),
    ("Glass", [0.75, 0.9, 1.0, 0.25], 0.0, 0.05, 0.0),
    ("Glow", [0.2, 0.8, 1.0, 1.0], 0.0, 0.5, 3.0),
    ("Mirror", [0.95, 0.95, 0.95, 1.0], 1.0, 0.03, 0.0),
];

fn material_props(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    use crate::ui::primitives::{
        dropdown_button, icon_button, menu_row, prop_row, secondary_button, swatch_chip, toggle_row,
    };
    use crate::ui::scrub::elastic_scrub_w;
    use crate::ui::tokens::{self, radius, space};

    let t = tokens::of(ui);
    let touch = tokens::is_touch(ui);
    let row_h = tokens::row_height(ui);
    let Some(o) = app.scene.get(id).cloned() else { return };
    if !o.has_surface() {
        ui.label(RichText::new(tr("Materials work on mesh, curve and text objects.")).color(t.ink_muted));
        return;
    }

    // Multi-material face slots bar (Desktop & Mobile).
    let slot_count = o.material_slot_count();
    if app.ui_state.active_mat_slot >= slot_count {
        app.ui_state.active_mat_slot = 0;
    }
    let active_slot = app.ui_state.active_mat_slot as u16;
    let is_mesh = o.mesh().is_some();
    if is_mesh {
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("Material Slots")).color(t.ink_secondary));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_enabled_ui(active_slot > 0, |ui| {
                    if icon_button(ui, Some(Icon::Trash), "", false, egui::Vec2::splat(row_h))
                        .on_hover_text(tr("Remove Slot"))
                        .clicked()
                    {
                        if let Some(target_obj) = app.scene.get_mut(id) {
                            target_obj.remove_material_slot(active_slot);
                        }
                        app.ui_state.active_mat_slot = (active_slot as usize).saturating_sub(1);
                        app.label("Remove Material Slot");
                    }
                });
                if icon_button(ui, Some(Icon::Plus), "", false, egui::Vec2::splat(row_h))
                    .on_hover_text(tr("Add Slot"))
                    .clicked()
                {
                    let new_slot = app
                        .scene
                        .get_mut(id)
                        .map(|target_obj| target_obj.add_material_slot(atlas_core::scene::Material::default()))
                        .unwrap_or(0);
                    app.ui_state.active_mat_slot = new_slot as usize;
                    app.label("Add Material Slot");
                }
            });
        });
        if slot_count > 1 {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = space::XS;
                for si in 0..slot_count {
                    let sm = o.material_at(si as u16);
                    let col = Color32::from_rgb(
                        (sm.base_color[0].clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0) as u8,
                        (sm.base_color[1].clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0) as u8,
                        (sm.base_color[2].clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0) as u8,
                    );
                    let lbl = if si == 0 {
                        format!("{} 0 ({})", tr("Slot"), tr("Base"))
                    } else {
                        format!("{} {si}", tr("Slot"))
                    };
                    if swatch_chip(ui, &lbl, col, app.ui_state.active_mat_slot == si, None).clicked() {
                        app.ui_state.active_mat_slot = si;
                    }
                }
            });
        }
        if app.mode == Mode::Edit && app.active() == Some(id) {
            ui.add_space(space::XS);
            ui.horizontal_wrapped(|ui| {
                if secondary_button(ui, Some(Icon::Check), tr("Assign to Selected Faces"), egui::Vec2::new(0.0, row_h)).clicked() {
                    let sel_faces = app
                        .scene
                        .get(id)
                        .and_then(|obj| obj.mesh())
                        .map(|mesh| mesh.selected_faces(&app.edit_sel))
                        .unwrap_or_default();
                    if sel_faces.is_empty() {
                        app.toast(tr("Select faces in Edit Mode first"));
                    } else {
                        if let Some(mesh) = app.scene.get_mut(id).and_then(|obj| obj.mesh_mut()) {
                            mesh.assign_material_to_faces(&sel_faces, app.ui_state.active_mat_slot as u16);
                        }
                        app.label("Assign Material Slot");
                    }
                }
                if secondary_button(ui, Some(Icon::Select), tr("Select Faces"), egui::Vec2::new(0.0, row_h)).clicked() {
                    let slot_u16 = app.ui_state.active_mat_slot as u16;
                    if let Some(mesh) = app.scene.get(id).and_then(|obj| obj.mesh()) {
                        let mut verts = std::collections::HashSet::new();
                        for (fi, f) in mesh.faces.iter().enumerate() {
                            if mesh.face_material(fi) == slot_u16 {
                                verts.extend(f.iter().copied());
                            }
                        }
                        app.edit_sel = verts;
                    }
                }
            });
        }
        ui.add_space(space::XS);
    }

    let Some(o) = app.scene.get(id).cloned() else { return };
    let slot_count = o.material_slot_count();
    if app.ui_state.active_mat_slot >= slot_count {
        app.ui_state.active_mat_slot = 0;
    }
    let active_slot = app.ui_state.active_mat_slot as u16;
    let mut m = o.material_at(active_slot).clone();
    let frame = app.frame.round();
    let presets = MATERIAL_PRESETS;
    let swatch_border = Color32::from_rgba_unmultiplied(
        t.ink_primary.r(),
        t.ink_primary.g(),
        t.ink_primary.b(),
        if t.dark { 36 } else { 56 },
    );

    if touch {
        // Mobile compact header: single 44pt row with [Preset v], [Render], and [...] so
        // Base Color, Alpha, Metallic, Roughness, and Emission sit immediately above the fold.
        let active_preset = presets.iter().find_map(|&(name, c, metal, rough, emit)| {
            let is_match = (m.base_color[0] - c[0]).abs() < 0.02
                && (m.base_color[1] - c[1]).abs() < 0.02
                && (m.base_color[2] - c[2]).abs() < 0.02
                && (m.metallic - metal).abs() < 0.02
                && (m.roughness - rough).abs() < 0.02
                && (m.emission - emit).abs() < 0.05;
            is_match.then_some(name)
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::XS;
            let preset_lbl = active_preset.map(tr).unwrap_or_else(|| tr("Preset"));
            let preset_btn = dropdown_button(
                ui,
                Some(Icon::Material),
                preset_lbl,
                active_preset.is_some()
                    || crate::ui::mobile_menu::is_open(
                        ui.ctx(),
                        crate::ui::mobile_menu::MenuKind::MaterialPresets(id),
                    ),
                true,
                egui::Vec2::new(104.0, row_h),
            );
            if crate::ui::shell::is_touch_ui(ui.ctx()) {
                if preset_btn.clicked() {
                    crate::ui::mobile_menu::toggle(
                        ui.ctx(),
                        crate::ui::mobile_menu::MenuKind::MaterialPresets(id),
                    );
                }
            } else {
                egui::Popup::menu(&preset_btn).show(|ui| {
                    ui.set_min_width(176.0);
                    ui.spacing_mut().interact_size.y = row_h;
                    for &(name, c, metal, rough, emit) in &presets {
                        let col = Color32::from_rgb(
                            (c[0].powf(1.0 / 2.2) * 255.0) as u8,
                            (c[1].powf(1.0 / 2.2) * 255.0) as u8,
                            (c[2].powf(1.0 / 2.2) * 255.0) as u8,
                        );
                        if swatch_chip(ui, tr(name), col, active_preset == Some(name), Some(164.0)).clicked() {
                            m.base_color = c;
                            m.metallic = metal;
                            m.roughness = rough;
                            m.emission = emit;
                            ui.close();
                        }
                    }
                });
            }

            if secondary_button(ui, Some(Icon::Render), tr("Render"), egui::Vec2::new(0.0, row_h)).clicked() {
                app.ui_state.props_tab = PropsTab::Render;
            }

            let more_btn = icon_button(
                ui,
                Some(Icon::More),
                "",
                crate::ui::mobile_menu::is_open(
                    ui.ctx(),
                    crate::ui::mobile_menu::MenuKind::MaterialMore(id),
                ),
                egui::Vec2::splat(row_h),
            )
            .on_hover_text(tr("More"));
            if crate::ui::shell::is_touch_ui(ui.ctx()) {
                if more_btn.clicked() {
                    crate::ui::mobile_menu::toggle(
                        ui.ctx(),
                        crate::ui::mobile_menu::MenuKind::MaterialMore(id),
                    );
                }
            } else {
                egui::Popup::menu(&more_btn).show(|ui| {
                    ui.set_min_width(196.0);
                    ui.spacing_mut().interact_size.y = row_h;
                    if menu_row(ui, Some(Icon::Material), tr("Material Editor"), "", false, true).clicked() {
                        crate::actions::Act::MaterialEditor.run(app, ui.ctx());
                        ui.close();
                    }
                    if menu_row(ui, Some(Icon::Nodes), tr("Node Editor"), "", false, true).clicked() {
                        crate::actions::Act::NodeEditor.run(app, ui.ctx());
                        ui.close();
                    }
                    if app.shading != Shading::Material
                        && menu_row(ui, Some(Icon::Material), tr("Material Preview"), "", false, true).clicked()
                    {
                        app.shading = Shading::Material;
                        ui.close();
                    }
                    if app.selection.len() > 1
                        && menu_row(ui, Some(Icon::Duplicate), tr("Copy material to selected"), "", false, true).clicked()
                    {
                        for s in app.selection.clone() {
                            if let Some(target_obj) = app.scene.get_mut(s) {
                                target_obj.material = m.clone();
                            }
                        }
                        app.label("Copy Material");
                        ui.close();
                    }
                });
            }
        });
    } else {
        ui.horizontal_wrapped(|ui| {
            if secondary_button(ui, Some(Icon::Material), tr("Material Editor"), egui::Vec2::ZERO).clicked() {
                crate::actions::Act::MaterialEditor.run(app, ui.ctx());
            }
            if secondary_button(ui, Some(Icon::Nodes), tr("Node Editor"), egui::Vec2::ZERO).clicked() {
                crate::actions::Act::NodeEditor.run(app, ui.ctx());
            }
        });
        if app.shading != Shading::Material {
            ui.add_space(space::XS);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(tr("Tip: switch to Material Preview to see lights and shine.")).color(t.ink_muted).small());
                if secondary_button(ui, Some(Icon::Material), tr("Material Preview"), egui::Vec2::ZERO).clicked() {
                    app.shading = Shading::Material;
                }
            });
        }
        ui.add_space(space::XS);
        ui.label(RichText::new(tr("Presets")).color(t.ink_secondary));
        let avail = ui.available_width().max(180.0);
        let cols = if avail >= 292.0 { 4 } else { 3 };
        let gap = space::XS;
        let chip_w = ((avail - gap * (cols as f32 - 1.0)) / cols as f32).floor().max(56.0);
        for row in presets.chunks(cols) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for &(name, c, metal, rough, emit) in row {
                    let col = Color32::from_rgb(
                        (c[0].powf(1.0 / 2.2) * 255.0) as u8,
                        (c[1].powf(1.0 / 2.2) * 255.0) as u8,
                        (c[2].powf(1.0 / 2.2) * 255.0) as u8,
                    );
                    let is_match = (m.base_color[0] - c[0]).abs() < 0.02
                        && (m.base_color[1] - c[1]).abs() < 0.02
                        && (m.base_color[2] - c[2]).abs() < 0.02
                        && (m.metallic - metal).abs() < 0.02
                        && (m.roughness - rough).abs() < 0.02
                        && (m.emission - emit).abs() < 0.05;
                    if swatch_chip(ui, tr(name), col, is_match, Some(chip_w)).clicked() {
                        m.base_color = c;
                        m.metallic = metal;
                        m.roughness = rough;
                        m.emission = emit;
                    }
                }
            });
        }
        ui.add_space(space::SM);
    }

    if active_slot == 0 {
        crate::ui::fx_rack::object_surface_fx_rack(app, ui, id);
        ui.add_space(space::XS);
    }

    let key_tip = tr("Insert a keyframe for this property on the current frame");
    if prop_row(ui, Some(key_slot(&o, &KEY_COLOR, frame)), key_tip, |ui, _| {
        ui.label(RichText::new(tr("Base Color")).color(t.ink_secondary));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let swatch = ui.color_edit_button_rgba_unmultiplied(&mut m.base_color);
            ui.painter().rect_stroke(
                swatch.rect,
                egui::CornerRadius::same(radius::CTRL),
                egui::Stroke::new(1.0, swatch_border),
                egui::StrokeKind::Inside,
            );
        });
    }) {
        app.key_property(id, &KEY_COLOR);
    }

    if touch {
        // Compact 2-column Alpha + Metallic pair aligned flush with Base Color / Emission via prop_row!
        prop_row(ui, None, "", |ui, w| {
            let half_w = ((w - space::XS) * 0.5).max(80.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = space::XS;
                elastic_scrub_w(ui, ("mat_alpha", id), tr("Alpha"), &mut m.base_color[3], 0.0, 1.0, 0.01, "", false, Some(half_w));
                elastic_scrub_w(ui, ("mat_metallic", id), tr("Metallic"), &mut m.metallic, 0.0, 1.0, 0.01, "", false, Some(half_w));
            });
        });
        prop_row(ui, None, "", |ui, w| {
            elastic_scrub_w(ui, ("mat_roughness", id), tr("Roughness"), &mut m.roughness, 0.0, 1.0, 0.01, "", false, Some(w));
        });
        if prop_row(ui, Some(key_slot(&o, &["emission"], frame)), key_tip, |ui, w| {
            elastic_scrub_w(ui, ("mat_emission", id), tr("Emission"), &mut m.emission, 0.0, 20.0, 0.05, "", false, Some(w));
        }) {
            app.key_property(id, &["emission"]);
        }
    } else {
        prop_row(ui, None, "", |ui, w| {
            elastic_scrub_w(ui, ("mat_alpha", id), tr("Alpha"), &mut m.base_color[3], 0.0, 1.0, 0.01, "", false, Some(w));
        });
        prop_row(ui, None, "", |ui, w| {
            elastic_scrub_w(ui, ("mat_metallic", id), tr("Metallic"), &mut m.metallic, 0.0, 1.0, 0.01, "", false, Some(w));
        });
        prop_row(ui, None, "", |ui, w| {
            elastic_scrub_w(ui, ("mat_roughness", id), tr("Roughness"), &mut m.roughness, 0.0, 1.0, 0.01, "", false, Some(w));
        });
        if prop_row(ui, Some(key_slot(&o, &["emission"], frame)), key_tip, |ui, w| {
            elastic_scrub_w(ui, ("mat_emission", id), tr("Emission"), &mut m.emission, 0.0, 20.0, 0.05, "", false, Some(w));
        }) {
            app.key_property(id, &["emission"]);
        }
    }

    ui.add_space(space::XS);
    toggle_row(ui, tr("Toon shading"), &mut m.toon);
    if m.toon {
        crate::ui_material::toon_controls(ui, &mut m);
    }
    crate::ui_uv::material_textures_ui(app, ui, &mut m);

    if &m != o.material_at(active_slot) {
        if let Some(target_obj) = app.scene.get_mut(id) {
            if let Some(dst) = target_obj.material_at_mut(active_slot) {
                *dst = m.clone();
            }
        }
        if active_slot == 0 {
            app.sync_object_surface_fx(id);
        }
        app.label("Material");
    }
    if !touch
        && app.selection.len() > 1
        && secondary_button(ui, Some(Icon::Duplicate), tr("Copy material to selected"), egui::Vec2::ZERO).clicked()
    {
        for s in app.selection.clone() {
            if let Some(target_obj) = app.scene.get_mut(s) {
                target_obj.material = m.clone();
            }
        }
        app.label("Copy Material");
    }
}

fn data_props(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    use crate::ui::primitives::{icon_button, prop_row, secondary_button, segmented_bar_full, toggle_row};
    use crate::ui::scrub::{elastic_scrub, elastic_scrub_w};
    use crate::ui::tokens::{self, space, type_scale};

    let t = tokens::of(ui);
    let Some(o) = app.scene.get(id).cloned() else { return };
    match &o.kind {
        ObjKind::CollectionInstance(name) => {
            ui.label(RichText::new(tr("Collection Instance")).color(t.ink_primary));
            ui.label(format!("{}: {name}", tr("Collection")));
            let n = app.scene.collection(name).map(|_| app.scene.instance_items(id).len()).unwrap_or(0);
            ui.label(format!("{}: {n}", tr("Objects")));
        }
        ObjKind::Mesh(m) => {
            let m = m.get();
            ui.label(
                RichText::new(format!(
                    "{}: {}  |  {}: {}  |  {}: {}",
                    tr("Vertices"),
                    m.verts.len(),
                    tr("Faces"),
                    m.faces.len(),
                    tr("Triangles"),
                    m.tri_count()
                ))
                .font(egui::FontId::monospace(type_scale::META))
                .color(t.ink_muted),
            );
            ui.add_space(space::XS);
            let mut smooth = m.smooth;
            if toggle_row(ui, tr("Smooth shading"), &mut smooth).changed() {
                app.set_smooth(smooth);
            }
            ui.add_space(space::XS);
            ui.horizontal_wrapped(|ui| {
                if crate::ui_world::has_settings(app) {
                    let on = app.ui_state.geo_open;
                    if icon_button(ui, Some(Icon::Settings), tr("Geometry settings"), on, egui::Vec2::ZERO)
                        .on_hover_text(tr("Size, segments, deformation and topology"))
                        .clicked()
                    {
                        app.ui_state.geo_open = !on;
                    }
                }
                let edit_btn = secondary_button(ui, Some(Icon::Edit), tr("Edit this mesh"), egui::Vec2::ZERO);
                let edit_btn = if crate::ui::shell::is_touch_ui(ui.ctx()) {
                    edit_btn
                } else {
                    edit_btn.on_hover_text("Tab")
                };
                if edit_btn.clicked() && app.mode == Mode::Object {
                    app.toggle_edit();
                }
            });
            ui.add_space(space::XS);
            crate::ui::primitives::disclosure(ui, ("mesh_remesh", id), tr("Remesh"), false, None, |ui| {
                elastic_scrub(
                    ui,
                    ("data_remesh_voxel", id),
                    tr("Voxel size"),
                    &mut app.ui_state.remesh_voxel,
                    0.005,
                    1.0,
                    0.005,
                    " m",
                    false,
                );
                toggle_row(ui, tr("Preserve sharp features"), &mut app.ui_state.remesh_preserve_sharp);
                if let Some((lo, hi)) = m.bounds() {
                    let ext = hi - lo;
                    let v = app.ui_state.remesh_voxel.max(0.005);
                    let gx = ((ext.x / v).ceil() as u32).max(1);
                    let gy = ((ext.y / v).ceil() as u32).max(1);
                    let gz = ((ext.z / v).ceil() as u32).max(1);
                    ui.label(
                        RichText::new(format!("{}: ~{}x{}x{}", tr("Grid"), gx, gy, gz))
                            .font(egui::FontId::monospace(type_scale::META))
                            .color(t.ink_muted),
                    );
                }
                if secondary_button(ui, Some(Icon::Grid), tr("Dual Contour Remesh"), egui::Vec2::ZERO).clicked() {
                    Act::RemeshDualContour.run(app, ui.ctx());
                }
            });
            crate::ui_rig::mesh_rig_panel(app, ui, id);
            if app.mode == Mode::Edit && app.active() == Some(id) {
                crate::mesh_tools::group_panel(app, ui);
            }
        }
        ObjKind::Light(l) => {
            let mut l2 = l.clone();
            let kinds = [LightKind::Point, LightKind::Sun, LightKind::Spot];
            let labels = [tr("Point"), tr("Sun"), tr("Spot")];
            let mut k_idx = kinds.iter().position(|&k| k == l2.kind).unwrap_or(0);
            if segmented_bar_full(ui, ("light_kind", id), &labels, &mut k_idx, tokens::row_height(ui)) {
                l2.kind = kinds[k_idx];
            }
            ui.add_space(space::XS);
            let key_tip = tr("Insert a keyframe for this property on the current frame");
            prop_row(ui, None, "", |ui, _| {
                ui.label(RichText::new(tr("Color")).color(t.ink_secondary));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.color_edit_button_rgb(&mut l2.color);
                });
            });
            let (pwr_lbl, pwr_max, pwr_step) = if l2.kind == LightKind::Sun {
                (tr("Strength"), 20.0, 0.1)
            } else {
                (tr("Power (W)"), 10000.0, 10.0)
            };
            if prop_row(ui, Some(key_slot(&o, &["power"], app.frame.round())), key_tip, |ui, w| {
                elastic_scrub_w(ui, ("light_pwr", id), pwr_lbl, &mut l2.power, 0.0, pwr_max, pwr_step, "", false, Some(w));
            }) {
                app.key_property(id, &["power"]);
            }
            if l2.kind == LightKind::Spot {
                prop_row(ui, None, "", |ui, w| {
                    elastic_scrub_w(ui, ("light_spot", id), tr("Spot size"), &mut l2.spot_angle, 1.0, 180.0, 1.0, " deg", false, Some(w));
                });
            }
            if &l2 != l {
                if let Some(target_obj) = app.scene.get_mut(id) {
                    target_obj.kind = ObjKind::Light(l2);
                }
                app.label("Light");
            }
            crate::ui_cinema::light_fx_props(app, ui, id);
            if app.shading != Shading::Material {
                ui.add_space(space::XS);
                ui.label(RichText::new(tr("Lights are visible in Material Preview and renders.")).color(t.ink_muted).small());
            }
        }
        ObjKind::Camera(c) => {
            let mut c2 = c.clone();
            let key_tip = tr("Insert a keyframe for this property on the current frame");
            if prop_row(ui, Some(key_slot(&o, &["fov"], app.frame.round())), key_tip, |ui, w| {
                elastic_scrub_w(ui, ("cam_fov", id), tr("Field of view"), &mut c2.fov_deg, 5.0, 150.0, 0.5, " deg", false, Some(w));
            }) {
                app.key_property(id, &["fov"]);
            }
            prop_row(ui, None, "", |ui, w| {
                elastic_scrub_w(ui, ("cam_near", id), tr("Clip start"), &mut c2.near, 0.001, 10.0, 0.01, " m", false, Some(w));
            });
            prop_row(ui, None, "", |ui, w| {
                elastic_scrub_w(ui, ("cam_far", id), tr("Clip end"), &mut c2.far, 1.0, 10000.0, 10.0, " m", false, Some(w));
            });
            if &c2 != c {
                if let Some(target_obj) = app.scene.get_mut(id) {
                    target_obj.kind = ObjKind::Camera(c2);
                }
                app.label("Camera");
            }
            crate::ui_format::camera_format_props(app, ui, id);
            crate::ui_look::camera_dof_props(app, ui, id);
            let active = app.scene.active_camera == Some(id);
            ui.add_space(space::XS);
            ui.horizontal_wrapped(|ui| {
                ui.add_enabled_ui(!active, |ui| {
                    if secondary_button(ui, Some(Icon::Camera), tr("Set Active Camera"), egui::Vec2::ZERO).clicked() {
                        app.set_active_camera();
                    }
                });
                if secondary_button(ui, Some(Icon::Eye), tr("Look through"), egui::Vec2::ZERO).clicked() {
                    app.scene.active_camera = Some(id);
                    app.camera_view = true;
                }
            });
            let align_btn = secondary_button(ui, Some(Icon::Focus), tr("Align Camera to View"), egui::Vec2::ZERO);
            let align_btn = if crate::ui::shell::is_touch_ui(ui.ctx()) {
                align_btn.on_hover_text(tr("Move this camera to where you are looking from"))
            } else {
                align_btn.on_hover_text(format!("{} (Ctrl+Alt+0)", tr("Move this camera to where you are looking from")))
            };
            if align_btn.clicked() {
                app.scene.active_camera = Some(id);
                app.align_camera_to_view();
            }
        }
        ObjKind::Empty => {
            ui.label(RichText::new(tr("An empty is a helper: use it as a parent or pivot.")).color(t.ink_muted));
            crate::ui_sim::empty_props(app, ui, id);
            crate::ui_sim::secondary_props(app, ui, id);
        }
        ObjKind::Armature(_) => {
            crate::ui_rig::armature_panel(app, ui, id);
        }
        ObjKind::Curve(c) => crate::ui_curve::curve_props(app, ui, id, c),
        ObjKind::Text(txt) => crate::ui_curve::text_props(app, ui, id, txt),
        ObjKind::Emitter(_) => {
            crate::ui_fx::emitter_props(app, ui, id);
        }
        ObjKind::Lattice(l) => lattice_props(app, ui, id, &o, l),
        ObjKind::Meta(mb) => {
            let mut b = mb.clone();
            elastic_scrub(ui, ("meta_r", id), tr("Radius"), &mut b.radius, 0.05, 5.0, 0.02, " m", false);
            elastic_scrub(ui, ("meta_s", id), tr("Stiffness"), &mut b.stiffness, 0.1, 4.0, 0.05, "", false)
                .on_hover_text(tr("Bigger values make the ball grow and fuse more"));
            elastic_scrub(ui, ("meta_res", id), tr("Cell size"), &mut b.resolution, 0.03, 0.5, 0.01, " m", false)
                .on_hover_text(tr("Smaller = smoother surface, slower"));
            if &b != mb {
                if let Some(target_obj) = app.scene.get_mut(id) {
                    target_obj.kind = ObjKind::Meta(b);
                }
                app.label("Metaball");
            }
            ui.add_space(space::XS);
            ui.label(RichText::new(tr("Metaballs with the same name (Ball, Ball.001...) fuse into one surface. Add > Metaball again to add more.")).color(t.ink_muted).small());
            ui.add_space(space::XS);
            act_button(ui, app, Act::ConvertMetaball, true);
        }
    }
}

fn lattice_props(app: &mut App, ui: &mut egui::Ui, id: ObjId, o: &Object, l: &atlas_core::deform::Lattice) {
    use crate::ui::primitives::secondary_button;
    use crate::ui::scrub::elastic_scrub_usize;
    use crate::ui::tokens::{self, space};

    let t = tokens::of(ui);
    let mut l2 = l.clone();
    ui.label(RichText::new(tr("Move the points to deform every mesh that uses this lattice (Modifiers > Lattice). Scale the lattice object to resize it.")).color(t.ink_muted).small());
    let mut res = l.res;
    ui.horizontal(|ui| {
        ui.label(RichText::new(tr("Points")).color(t.ink_secondary));
        for (a, n) in ["U", "V", "W"].iter().enumerate() {
            ui.label(*n);
            ui.add(egui::DragValue::new(&mut res[a]).update_while_editing(false).range(2..=atlas_core::deform::Lattice::MAX_RES));
        }
    });
    if res != l.res {
        l2.set_res(res);
    }
    let n = l2.points.len();
    if n == 0 {
        return;
    }
    let sel = app.ui_state.lat_pt.min(n - 1);
    let mut sel2 = sel;
    elastic_scrub_usize(ui, ("lat_pt", id), tr("Active point"), &mut sel2, 0, n - 1, "");
    app.ui_state.lat_pt = sel2;
    let sel = sel2;
    let mut p = l2.points[sel];
    if vec3_row(ui, "Position", &mut p, 0.01, "") {
        l2.points[sel] = p;
    }
    ui.add_space(space::XS);
    ui.horizontal_wrapped(|ui| {
        if secondary_button(ui, Some(Icon::Reset), tr("Reset points"), egui::Vec2::ZERO)
            .on_hover_text(tr("Back to the undeformed grid"))
            .clicked()
        {
            l2.reset();
        }
        if secondary_button(ui, None, tr("Bulge"), egui::Vec2::ZERO)
            .on_hover_text(tr("Push the outer points away from the centre"))
            .clicked()
        {
            for i in 0..n {
                let r = l2.rest_of(i);
                l2.points[i] = r * 1.25;
            }
        }
        if secondary_button(ui, None, tr("Taper"), egui::Vec2::ZERO)
            .on_hover_text(tr("Make the top narrower than the bottom"))
            .clicked()
        {
            for i in 0..n {
                let r = l2.rest_of(i);
                let k = 1.0 - 0.6 * (r.z + 0.5);
                l2.points[i] = Vec3::new(r.x * k, r.y * k, r.z);
            }
        }
    });
    let paths = atlas_core::scene::lattice_paths(&l2);
    let keyed = paths.iter().any(|p| o.action.curves.contains_key(p));
    let key_ic = if keyed { Icon::Diamond } else { Icon::DiamondOutline };
    if secondary_button(ui, Some(key_ic), tr("Key all points"), egui::Vec2::ZERO)
        .on_hover_text(tr("Insert a keyframe for every point on the current frame"))
        .clicked()
    {
        let refs: Vec<&str> = paths.iter().map(|s| s.as_str()).collect();
        app.key_property(id, &refs);
    }
    if &l2 != l {
        if let Some(target_obj) = app.scene.get_mut(id) {
            target_obj.kind = ObjKind::Lattice(Box::new(l2));
        }
        app.label("Lattice");
    }
}

fn scene_props(app: &mut App, ui: &mut egui::Ui) {
    use crate::ui::primitives::{hairline_sep, toggle_row};
    use crate::ui::scrub::elastic_scrub;
    use crate::ui::tokens::{self, space, type_scale};

    let t = tokens::of(ui);
    let mut s = app.scene.clone();
    egui::Grid::new("scene").num_columns(2).spacing([space::SM, space::XS]).show(ui, |ui| {
        ui.label(RichText::new(tr("Start frame")).color(t.ink_secondary));
        ui.add(egui::DragValue::new(&mut s.frame_start).update_while_editing(false).range(-10000..=s.frame_end));
        ui.end_row();
        ui.label(RichText::new(tr("End frame")).color(t.ink_secondary));
        ui.add(egui::DragValue::new(&mut s.frame_end).update_while_editing(false).range(s.frame_start..=100000));
        ui.end_row();
        ui.label(RichText::new(tr("Frame rate")).color(t.ink_secondary));
        egui::ComboBox::from_id_salt("fps").selected_text(format!("{} fps", s.fps)).show_ui(ui, |ui| {
            for f in [12, 24, 25, 30, 50, 60] {
                ui.selectable_value(&mut s.fps, f, format!("{f} fps"));
            }
        });
        ui.end_row();
        ui.label(RichText::new(tr("Camera")).color(t.ink_secondary));
        let cam_name = s.active_camera.and_then(|c| s.get(c)).map(|o| o.name.clone()).unwrap_or_else(|| tr("None").into());
        egui::ComboBox::from_id_salt("cam").selected_text(cam_name).show_ui(ui, |ui| {
            for o in app.scene.objects.iter().filter(|o| matches!(o.kind, ObjKind::Camera(_))) {
                ui.selectable_value(&mut s.active_camera, Some(o.id), &o.name);
            }
        });
        ui.end_row();
    });
    hairline_sep(ui);
    ui.label(RichText::new(tr("World")).font(tokens::font_semibold(type_scale::TITLE)).color(t.ink_primary));
    ui.horizontal(|ui| {
        ui.label(RichText::new(tr("Background")).color(t.ink_secondary));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.color_edit_button_rgb(&mut s.world.color);
        });
    });
    elastic_scrub(ui, "world_ambient", tr("Ambient light"), &mut s.world.ambient, 0.0, 2.0, 0.05, "", false);
    toggle_row(ui, tr("Default sun"), &mut s.world.default_light)
        .on_hover_text(tr("Light the scene when it has no lights"));
    hairline_sep(ui);
    crate::ui::primitives::disclosure(
        ui,
        "scene_3d_cursor",
        tr("3D Cursor"),
        false,
        None,
        |ui| {
            ui.label(RichText::new(tr("3D Cursor (new objects appear here)")).color(t.ink_muted).small());
            vec3_row(ui, "Location", &mut s.cursor, 0.05, " m");
        },
    );
    if s != app.scene {
        app.scene = s;
        app.label("Scene Settings");
    }
    crate::ui::primitives::disclosure(
        ui,
        "scene_gravity",
        tr("Gravity & Physics"),
        false,
        None,
        |ui| {
            crate::ui_fx::gravity_props(app, ui);
        },
    );
}

fn render_props(app: &mut App, ui: &mut egui::Ui) {
    use crate::ui::primitives::{
        disclosure, hairline_sep, pill_toggle_button, primary_cta, secondary_button,
        segmented_bar_full, toggle_row,
    };
    use crate::ui::scrub::elastic_scrub_u32;
    use crate::ui::tokens::{self, space, type_scale};

    let t = tokens::of(ui);
    let row_h = tokens::row_height(ui);
    let is_touch = crate::ui::shell::is_touch_ui(ui.ctx());

    // 3 crisp sub-tabs: Output | Look & Sky | Advanced
    let mut sub = (app.ui_state.render_subtab as usize).min(2);
    let tabs = [tr("Output"), tr("Look & Sky"), tr("Advanced")];
    if segmented_bar_full(ui, "render_subtabs", &tabs, &mut sub, row_h) {
        app.ui_state.render_subtab = sub as u8;
    }
    ui.add_space(space::SM);

    match sub {
        0 => {
            // Quick Camera Framing Row
            ui.label(
                RichText::new(tr("Camera Framing"))
                    .font(tokens::font_semibold(type_scale::META))
                    .color(t.ink_secondary),
            );
            ui.add_space(space::XS);
            ui.horizontal_wrapped(|ui| {
                let align_btn = secondary_button(
                    ui,
                    Some(Icon::Focus),
                    tr("Align Camera to View"),
                    egui::Vec2::new(0.0, row_h),
                );
                let align_btn = if is_touch {
                    align_btn
                } else {
                    align_btn.on_hover_text("Ctrl+Alt+0")
                };
                if align_btn.clicked() {
                    Act::AlignCameraToView.run(app, ui.ctx());
                }
                let cam_btn = pill_toggle_button(
                    ui,
                    Some(Icon::Camera),
                    tr("Camera View"),
                    app.camera_view,
                    egui::Vec2::new(0.0, row_h),
                );
                let cam_btn = if is_touch {
                    cam_btn
                } else {
                    cam_btn.on_hover_text("0")
                };
                if cam_btn.clicked() {
                    Act::ViewCamera.run(app, ui.ctx());
                }
            });
            crate::ui_format::render_camera_picker(app, ui);

            hairline_sep(ui);

            // 1-Click Studio Render Actions
            let busy = app.render_job.is_some();
            ui.add_enabled_ui(!busy, |ui| {
                let still_btn = primary_cta(
                    ui,
                    Some(Icon::Render),
                    tr("Render Still (PNG)"),
                    egui::Vec2::new(ui.available_width(), row_h),
                );
                let still_btn = if is_touch { still_btn } else { still_btn.on_hover_text("F12") };
                if still_btn.clicked() {
                    app.start_render(false);
                }
                ui.add_space(space::XS);
                ui.horizontal_wrapped(|ui| {
                    if secondary_button(
                        ui,
                        Some(Icon::Render),
                        tr("Transparent PNG"),
                        egui::Vec2::new(0.0, row_h),
                    )
                    .on_hover_text(tr("Render a PNG image with transparent alpha background"))
                    .clicked()
                    {
                        Act::RenderTransparentPng.run(app, ui.ctx());
                    }
                    if secondary_button(
                        ui,
                        Some(Icon::Rotate),
                        tr("Turntable 360"),
                        egui::Vec2::new(0.0, row_h),
                    )
                    .on_hover_text(tr("Render a 360-degree turntable GIF around the model"))
                    .clicked()
                    {
                        Act::RenderTurntable.run(app, ui.ctx());
                    }
                    if secondary_button(
                        ui,
                        Some(Icon::Camera),
                        tr("Export Video (WebM)"),
                        egui::Vec2::new(0.0, row_h),
                    )
                    .on_hover_text(tr("Render Animation as WebM (transparent)"))
                    .clicked()
                    {
                        Act::RenderWebm.run(app, ui.ctx());
                    }
                });
                ui.add_space(space::XS);
                ui.horizontal_wrapped(|ui| {
                    let anim_btn = secondary_button(ui, Some(Icon::Play), tr("PNG Seq"), egui::Vec2::ZERO);
                    let anim_btn = if is_touch { anim_btn } else { anim_btn.on_hover_text("Ctrl+F12") };
                    if anim_btn.clicked() {
                        app.start_render(true);
                    }
                    if secondary_button(ui, None, "GIF", egui::Vec2::ZERO)
                        .on_hover_text(tr("Render Animation as GIF"))
                        .clicked()
                    {
                        app.start_render_gif();
                    }
                    if secondary_button(ui, Some(Icon::Camera), "MP4", egui::Vec2::ZERO)
                        .on_hover_text(tr("Render Animation as MP4"))
                        .clicked()
                    {
                        app.start_render_mp4();
                    }
                    if secondary_button(ui, Some(Icon::Sheet), tr("Render Queue"), egui::Vec2::ZERO)
                        .on_hover_text(tr("Line up several renders and let them run one after another. The list is saved with the project."))
                        .clicked()
                    {
                        app.rq.open = true;
                    }
                });
            });

            hairline_sep(ui);

            // Clean Resolution & Aspect Presets
            ui.label(
                RichText::new(tr("Resolution & Aspect"))
                    .font(tokens::font_semibold(type_scale::META))
                    .color(t.ink_secondary),
            );
            ui.add_space(space::XS);
            let (cur_w, cur_h) = app.scene.render_size();
            let presets = [
                ("1080p 16:9", 1920u32, 1080u32),
                ("Square 1:1", 1080u32, 1080u32),
                ("Vertical 9:16", 1080u32, 1920u32),
                ("4K", 3840u32, 2160u32),
            ];
            let mut set_wh: Option<(u32, u32)> = None;
            ui.horizontal_wrapped(|ui| {
                for (lbl, pw, ph) in presets {
                    let on = cur_w == pw && cur_h == ph;
                    if pill_toggle_button(ui, None, tr(lbl), on, egui::Vec2::new(0.0, row_h)).clicked() {
                        set_wh = Some((pw, ph));
                    }
                }
            });
            ui.add_space(space::XS);
            let mut w = cur_w;
            let mut h = cur_h;
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Width")).color(t.ink_secondary));
                ui.add(egui::DragValue::new(&mut w).update_while_editing(false).range(atlas_core::cam_format::MIN_SIDE..=atlas_core::cam_format::MAX_SIDE).suffix(" px"));
                ui.label("x");
                ui.label(RichText::new(tr("Height")).color(t.ink_secondary));
                ui.add(egui::DragValue::new(&mut h).update_while_editing(false).range(atlas_core::cam_format::MIN_SIDE..=atlas_core::cam_format::MAX_SIDE).suffix(" px"));
            });
            if (w, h) != (cur_w, cur_h) {
                set_wh = Some((w, h));
            }
            if let Some((nw, nh)) = set_wh {
                let own = app.scene.active_camera.filter(|&id| {
                    matches!(app.scene.get(id).map(|o| &o.kind), Some(ObjKind::Camera(c)) if c.format.is_some())
                });
                if let Some(cid) = own {
                    let mut f = app.scene.camera_format(cid);
                    f.set_size(nw, nh);
                    if let Some(ObjKind::Camera(c)) = app.scene.get_mut(cid).map(|o| &mut o.kind) {
                        c.format = Some(f);
                    }
                } else {
                    app.scene.render.width = nw;
                    app.scene.render.height = nh;
                }
                app.label("Render Settings");
            }

            ui.add_space(space::XS);
            let mut r = app.scene.render.clone();
            elastic_scrub_u32(ui, "render_samples", tr("Smooth edges"), &mut r.samples, 1, 4, "x");
            toggle_row(ui, tr("Transparent background"), &mut r.transparent)
                .on_hover_text(tr("The sky is left out: PNG, GIF and WebM keep it see-through. MP4 cannot."));
            if r != app.scene.render {
                app.scene.render = r;
                app.label("Render Settings");
            }
        }
        1 => {
            crate::ui_look::look_sky_tab(app, ui);
        }
        _ => {
            let prog_badge = if app.scene.progressive.is_on() {
                Some(format!("{}x", app.scene.progressive.passes))
            } else {
                None
            };
            disclosure(
                ui,
                "adv_progressive",
                tr("Progressive render"),
                app.scene.progressive.is_on(),
                prog_badge.as_deref(),
                |ui| {
                    crate::ui_cinema::progressive_props(app, ui);
                },
            );
            disclosure(ui, "adv_guides_mem", tr("Platforms, Guides & Memory"), false, None, |ui| {
                crate::ui_format::render_guides_and_memory(app, ui);
            });
            crate::ui_look::look_advanced_tab(app, ui);
        }
    }
}

// ------------------------------------------------------------------ windows

fn windows(app: &mut App, ctx: &egui::Context) {
    crate::render_queue::window(app, ctx);
    crate::ui_look::windows(app, ctx);
    crate::mesh_tools::windows(app, ctx);
    if app.delete_menu {
        let mut open = true;
        let win = egui::Window::new(tr("Delete or dissolve")).open(&mut open).collapsible(false).resizable(false);
        crate::ui::shell::mobile_constrain_compact_dialog(ctx, win).show(ctx, |ui| {
            for action in [Act::Delete, Act::Dissolve] {
                if act_button(ui, app, action, false) {
                    app.delete_menu = false;
                }
            }
        });
        app.delete_menu &= open;
    }
    // Single-slot TOP_CENTER non-blocking toast (below header / top corners).
    crate::ui::toasts::show(app, ctx);

    if let Some(at) = app.ui_state.add_menu_at {
        let mut close = false;
        let area = egui::Area::new(egui::Id::unique("addmenu")).order(egui::Order::Foreground).fixed_pos(at).show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_min_width(180.0);
                ui.label(RichText::new(format!("➕ {}", tr("Add"))).strong());
                ui.separator();
                let before = app.scene.objects.len();
                let mesh_before = app.edit_sel.clone();
                add_menu_items(ui, app);
                if app.scene.objects.len() != before || app.edit_sel != mesh_before {
                    close = true;
                }
            });
        });
        if close || ctx.input(|i| i.key_pressed(egui::Key::Escape)) || ctx.input(|i| i.pointer.any_pressed()) && !area.response.contains_pointer() && !egui::Popup::is_any_open(ctx) {
            app.ui_state.add_menu_at = None;
        }
    }

    palette(app, ctx);
    crate::ui_outliner::col_pick_window(app, ctx);
    crate::ux::favorites_popup(app, ctx);
    crate::ux::history_window(app, ctx);
    crate::ux::pie_window(app, ctx);
    crate::ui_script::window(app, ctx);
    crate::ui_uv::uv_window(app, ctx);
    crate::ui_world::geometry_window(app, ctx);
    crate::ui_material::window(app, ctx);
    crate::ui_nodes::window(app, ctx);
    crate::ui::fx_rack::browser_window(app, ctx);
    crate::ui_select::window(app, ctx);
    crate::stability::windows(app, ctx);



    if app.ui_state.export_for.is_some() {
        export_options_window(app, ctx);
    }

    if app.ui_state.prefs_open {
        let mut open = true;
        let max_h = (crate::ui::shell::safe_rect(ctx).height() - 80.0).max(120.0);
        let win = egui::Window::new(tr("Preferences"))
            .open(&mut open)
            .resizable(false)
            .collapsible(false);
        crate::ui::shell::mobile_constrain_window(ctx, win)
            .show(ctx, |ui| egui::ScrollArea::vertical().max_height(max_h).auto_shrink([true, true]).show(ui, |ui| prefs_ui(app, ui)));
        app.ui_state.prefs_open = open;
    }

    if app.ui_state.help_open {
        let mut open = true;
        let size = ctx.content_rect().size();
        let win = egui::Window::new(tr("Help and Manual"))
            .open(&mut open)
            .default_size([(size.x - 40.0).clamp(280.0, 640.0), (size.y - 80.0).clamp(220.0, 520.0)]);
        crate::ui::shell::mobile_constrain_window(ctx, win).show(ctx, |ui| help_ui(app, ui));
        app.ui_state.help_open = open;
    }

    glb_export_window(app, ctx);

    if app.ui_state.about_open {
        let mut open = true;
        let win = egui::Window::new(tr("About ATLAS 3D")).open(&mut open).resizable(false).collapsible(false);
        crate::ui::shell::mobile_constrain_compact_dialog(ctx, win).show(ctx, |ui| {
            ui.heading(RichText::new("ATLAS 3D").color(tokens::of(ui).accent));
            ui.label(format!("{} {}", tr("Version"), crate::app::VERSION));
            ui.label(tr("Lightweight 3D modeling and animation, written in Rust."));
            ui.label(tr("Inspired by Blender's workflow. Not affiliated with the Blender Foundation."));
        });
        app.ui_state.about_open = open;
    }

    if app.ui_state.render_view {
        let mut open = true;
        let win = egui::Window::new(tr("Render Result")).open(&mut open).default_size([720.0, 460.0]);
        // On a phone: a window just the size of the picture and its buttons,
        // centred in the free part of the screen (a full-screen window left
        // most of it empty).
        let touch = crate::ui::shell::is_touch_ui(ctx);
        let free = crate::ui::shell::editor_free_rect(ctx).shrink(8.0);
        let win = if touch {
            win.constrain_to(free)
                .order(egui::Order::Foreground)
                .anchor(egui::Align2::CENTER_CENTER, free.center() - ctx.content_rect().center())
                .movable(false)
                .collapsible(false)
                .resizable(false)
                .max_width(free.width().min(520.0))
        } else {
            win
        };
        win.show(ctx, |ui| {
            if touch {
                // Phone: the picture as big as fits on the left, the buttons
                // stacked on its right, so the window has no empty space.
                let col_w = 170.0;
                let max = egui::vec2((free.width() - col_w - 40.0).max(120.0), (free.height() - 56.0).max(90.0));
                ui.horizontal_top(|ui| {
                    render_result_image(ui, app, max);
                    ui.vertical(|ui| {
                        ui.set_width(col_w);
                        render_result_buttons(ui, app, egui::vec2(col_w, 0.0));
                    });
                });
            } else {
                ui.horizontal_wrapped(|ui| render_result_buttons(ui, app, egui::Vec2::ZERO));
                let avail = ui.available_size();
                render_result_image(ui, app, avail);
            }
        });
        app.ui_state.render_view = open;
    }

    crate::ui_bake::window(app, ctx);
    if app.ui_state.sounds_open {
        sounds_window(app, ctx);
    }
    crate::record::banner(app, ctx);

    if let Some(c) = &app.ui_state.confirm {
        let overwrite = matches!(c, Confirm::UvTemplate(_));
        let what = match c {
            Confirm::Quit => tr("Quit"),
            Confirm::New => tr("New Scene"),
            _ => tr("Open"),
        };
        let mut choice = None;
        egui::Modal::new(egui::Id::unique("confirm")).show(ctx, |ui| {
            ui.set_width(340.0);
            ui.heading(if overwrite { tr("Replace existing UV template?") } else { tr("Unsaved changes") });
            if !overwrite { ui.label(tr("Do you want to save your changes first?")); }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if !overwrite && crate::ui::primitives::primary_cta(ui, Some(Icon::Save), tr("Save"), egui::Vec2::ZERO).clicked() {
                    choice = Some(1);
                }
                if ui.button(if overwrite { tr("Replace").to_string() } else { format!("{} {what}", tr("Don't save,")) }).clicked() {
                    choice = Some(2);
                }
                if ui.button(tr("Cancel")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    choice = Some(0);
                }
            });
        });
        if let Some(ch) = choice {
            let c = app.ui_state.confirm.take().unwrap();
            if ch == 1 {
                app.save(false);
                if app.is_dirty() {
                    return; // save cancelled
                }
            }
            if ch >= 1 {
                if !overwrite { app.saved_marker(); }
                match c {
                    Confirm::UvTemplate(p) => crate::ui_uv::save_template(app, p),
                    Confirm::New => app.new_scene(),
                    Confirm::Open => app.open_dialog(),
                    Confirm::OpenPath(p) => app.load_path(p),
                    Confirm::Project(name) => app.open_project(&name),
                    Confirm::Quit => {
                        app.ui_state.allow_close = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
            }
        }
    }
}

/// Paints a machined recessed well (`paint_recessed_well`) around a `DragValue` input.
fn recessed_drag_value(
    ui: &mut egui::Ui,
    add_dv: impl FnOnce(&mut egui::Ui) -> egui::Response,
) -> egui::Response {
    use crate::ui::primitives::paint_recessed_well;
    use crate::ui::tokens::{self, radius};
    let t = tokens::of(ui);
    let res = egui::Frame::NONE
        .inner_margin(egui::Margin::symmetric(2, 1))
        .show(ui, |ui| {
            ui.visuals_mut().widgets.inactive.bg_fill = t.bg_well;
            ui.visuals_mut().widgets.inactive.bg_stroke = egui::Stroke::NONE;
            ui.visuals_mut().widgets.hovered.bg_fill = t.bg_well;
            ui.visuals_mut().widgets.hovered.bg_stroke = egui::Stroke::NONE;
            ui.visuals_mut().widgets.active.bg_fill = t.bg_well;
            ui.visuals_mut().widgets.active.bg_stroke = egui::Stroke::NONE;
            add_dv(ui)
        });
    let border = if res.inner.dragged() || res.inner.has_focus() {
        t.accent
    } else if res.inner.hovered() {
        t.accent_edge
    } else {
        t.hairline
    };
    paint_recessed_well(
        ui.painter(),
        res.response.rect,
        egui::CornerRadius::same(radius::CTRL),
        Color32::TRANSPARENT,
        border,
        &t,
    );
    res.inner
}

fn sounds_window(app: &mut App, ctx: &egui::Context) {
    let mut open = true;
    let mut remove = None;
    let mut changed = false;
    let win = egui::Window::new(tr("Sounds")).open(&mut open).default_size([460.0, 300.0]);
    crate::ui::shell::mobile_constrain_window(ctx, win).show(ctx, |ui| {
        ui.horizontal(|ui| {
            act_button(ui, app, Act::AddSound, false);
            if app.recorder.busy() {
                act_button(ui, app, Act::StopRecording, false);
            } else {
                act_button(ui, app, Act::RecordVoice, false);
            }
        });
        ui.separator();
        if app.scene.sounds.is_empty() {
            ui.label(RichText::new(tr("No sounds yet: add one to hear it with the animation.")).weak());
        }
        let cur = app.frame.round() as i32;
        for (i, clip) in app.scene.sounds.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(clip.short_name()).strong());
                if let Some(d) = app.audio.duration(clip) {
                    ui.label(RichText::new(format!("{d:.1} s")).weak());
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if crate::ui::primitives::secondary_button(ui, Some(Icon::Trash), tr("Remove"), egui::Vec2::ZERO).clicked() {
                        remove = Some(i);
                    }
                });
            });
            ui.label(RichText::new(clip.file.clone()).weak().size(11.0));
            ui.horizontal(|ui| {
                ui.label(tr("Start frame"));
                if recessed_drag_value(ui, |ui| ui.add(egui::DragValue::new(&mut clip.start).update_while_editing(false))).changed() {
                    changed = true;
                }
                if ui.button(tr("Use current frame")).on_hover_text(format!("{} ({cur})", tr("Start the sound on this frame"))).clicked() {
                    clip.start = cur;
                    changed = true;
                }
            });
            if ui.add(egui::Slider::new(&mut clip.volume, 0.0..=1.0).text(tr("Volume"))).changed() {
                clip.volume = clip.volume.clamp(0.0, 1.0);
                changed = true;
            }
            ui.separator();
        }
        ui.label(RichText::new(tr("Sounds play while the animation plays.")).weak());
        if !app.audio.has_device() {
            ui.label(RichText::new(tr("No audio device: sounds stay silent.")).weak());
        }
    });
    if changed {
        app.label("Edit Sound");
    }
    if let Some(i) = remove {
        app.remove_sound(i);
    }
    app.ui_state.sounds_open = open;
}

fn prefs_ui(app: &mut App, ui: &mut egui::Ui) {
    let rect = crate::ui::shell::safe_rect(ui.ctx());
    let max_h = (rect.height() - 120.0).max(120.0);
    let min_w = if crate::ui::shell::is_touch_ui(ui.ctx()) {
        (rect.width() - 36.0).max(180.0)
    } else {
        440.0f32.min(rect.width() - 60.0)
    };
    ui.set_min_width(min_w);
    match crate::ux::prefs_tabs(app, ui) {
        0 => {
            egui::ScrollArea::vertical().max_height(max_h).auto_shrink([true, true]).show(ui, |ui| prefs_grid(app, ui));
        }
        1 => crate::ux::favorites_editor(app, ui, max_h),
        _ => crate::ux::shortcuts_editor(app, ui, max_h),
    }
    crate::theme::apply(ui.ctx(), &app.prefs);
}

fn prefs_grid(app: &mut App, ui: &mut egui::Ui) {
    egui::Grid::new("prefs").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
        ui.label(tr("Language"));
        ui.horizontal_wrapped(|ui| {
            for l in Lang::ALL {
                if ui.selectable_label(app.prefs.lang == l, l.native_name()).clicked() {
                    app.prefs.lang = l;
                    atlas_core::i18n::set_lang(l);
                    app.prefs_dirty = true;
                }
            }
        });
        ui.end_row();
        ui.label(tr("Interface size"));
        let mut s = app.prefs.ui_scale;
        if ui.add(egui::Slider::new(&mut s, 0.7..=2.0).step_by(0.05)).changed() {
            app.prefs.ui_scale = s;
        }
        ui.end_row();
        if app.prefs.touch || cfg!(target_os = "android") {
            ui.label(tr("Touch button size"));
            ui.add(egui::Slider::new(&mut app.prefs.touch_button_size, 40.0..=64.0).suffix(" pt"));
            ui.end_row();
        }
        ui.label(tr("Selection outline"));
        ui.horizontal(|ui| {
            let mut on = app.prefs.overlays.outline_tenths > 0;
            if ui.checkbox(&mut on, tr("Show")).changed() {
                app.prefs.overlays.outline_tenths = if on { 16 } else { 0 };
            }
            if on {
                let mut t = app.prefs.overlays.outline_tenths as f32 / 10.0;
                if ui.add(egui::Slider::new(&mut t, 0.5..=atlas_core::ux::OUTLINE_MAX as f32 / 10.0).step_by(0.1).suffix(" px")).changed() {
                    app.prefs.overlays.outline_tenths = (t * 10.0).round() as u8;
                }
            }
        });
        ui.end_row();
        ui.label(tr("Start screen background"));
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr("Choose image…")).clicked() {
                crate::actions::Act::HomeBackground.run(app, ui.ctx());
            }
            if !app.prefs.home_bg.is_empty() && ui.button(tr("Remove")).clicked() {
                crate::actions::Act::ClearHomeBackground.run(app, ui.ctx());
            }
        });
        ui.end_row();
        ui.label(tr("Start-up animation"));
        ui.checkbox(&mut app.prefs.show_intro, tr("Show the logo animation when the app starts"));
        ui.end_row();
        ui.label(tr("Theme"));
        ui.horizontal(|ui| {
            ui.selectable_value(&mut app.prefs.dark, true, tr("Dark"));
            ui.selectable_value(&mut app.prefs.dark, false, tr("Light"));
        });
        ui.end_row();
        ui.label(tr("Interface style"));
        crate::ui::shell::style_picker(app, ui);
        ui.end_row();
        ui.label(tr("Touch mode"));
        ui.checkbox(&mut app.prefs.touch, tr("Bigger handles, one-finger drag orbits"));
        ui.end_row();
        ui.label(tr("Button names in toolbar"));
        ui.checkbox(&mut app.prefs.toolbar_labels, "");
        ui.end_row();
        ui.label(tr("Undo steps"));
        if ui.add(egui::Slider::new(&mut app.prefs.undo_steps, 8..=256)).changed() {
            app.history.set_limit(app.prefs.undo_steps);
        }
        ui.end_row();
        ui.label(tr("Auto-save every"));
        ui.add(egui::Slider::new(&mut app.prefs.autosave_min, 0..=30).suffix(" min")).on_hover_text(tr("0 turns auto-save off"));
        ui.end_row();
    });
    crate::stability::prefs_ui(app, ui);
    crate::ui_script::prefs_section(app, ui);
    crate::theme::apply(ui.ctx(), &app.prefs);
}

fn palette(app: &mut App, ctx: &egui::Context) {
    let Some(mut q) = app.ui_state.palette.take() else { return };
    let mut run = None;
    let mut run_addon = None;
    let mut keep = true;
    let search_id = egui::Id::unique("command_search_input");
    if std::mem::take(&mut app.ui_state.palette_focus_pending) {
        ctx.memory_mut(|memory| memory.request_focus(search_id));
    }
    let is_touch = crate::ui::shell::is_touch_ui(ctx);
    let available = crate::ui::shell::safe_rect(ctx);
    let content = ctx.content_rect();
    let margin = 8.0;
    let width = (available.width() - 2.0 * margin).clamp(80.0, 440.0);
    let height = (available.height() - 2.0 * margin).clamp(60.0, 380.0);
    let top_y = (available.top() - content.top()) + margin;
    let t = tokens::ctx(ctx);
    egui::Window::new("palette")
        .title_bar(false)
        .resizable(false)
        .frame(crate::ui::primitives::popup_frame(&t, 12, egui::Margin::same(10)))
        .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, top_y))
        .fixed_size([width, height])
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                let (ic_r, _) = ui.allocate_exact_size(egui::Vec2::splat(16.0), egui::Sense::hover());
                icons::paint(ui.painter(), ic_r, Icon::Search, t.accent);
                let r = ui.add(egui::TextEdit::singleline(&mut q).id(search_id).hint_text(tr("Type to search any command...")).desired_width((ui.available_width() - 36.0).max(80.0)));
                if r.changed() {
                    app.ui_state.palette_sel = 0;
                }
                if crate::ui::primitives::icon_button(ui, Some(Icon::Close), "", false, egui::Vec2::splat(28.0))
                    .on_hover_text(tr("Close"))
                    .clicked()
                {
                    keep = false;
                }
            });
            ui.separator();
            let ql = q.to_lowercase();
            let list: Vec<Act> = Act::all()
                .into_iter()
                .filter(|a| ql.is_empty() || tr(a.label()).to_lowercase().contains(&ql) || a.label().to_lowercase().contains(&ql))
                .collect();
            // Enabled add-ons show up here too, after the built-in commands.
            let addon_hits: Vec<usize> = crate::ui_script::enabled_addons(app)
                .into_iter()
                .filter(|i| {
                    let a = &app.script.addons[*i];
                    ql.is_empty() || a.name.to_lowercase().contains(&ql) || a.description.to_lowercase().contains(&ql)
                })
                .collect();
            let (down, up, enter, esc) = ui.input(|i| (i.key_pressed(egui::Key::ArrowDown), i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
            let n = list.len() + addon_hits.len();
            if down && n > 0 {
                app.ui_state.palette_sel = (app.ui_state.palette_sel + 1) % n;
            }
            if up && n > 0 {
                app.ui_state.palette_sel = (app.ui_state.palette_sel + n - 1) % n;
            }
            if esc {
                keep = false;
            }
            egui::ScrollArea::vertical().show(ui, |ui| {
                for (i, a) in list.iter().enumerate() {
                    let en = a.enabled(app);
                    let sel = i == app.ui_state.palette_sel;
                    let star = if app.prefs.favorites.contains(&a.id()) { "*" } else { " " };
                    let mut btn = egui::Button::selectable(sel, format!("{star} {}", tr(a.label())));
                    if !is_touch {
                        btn = btn.shortcut_text(a.shortcut_text());
                    }
                    let r = ui.add_enabled(en, btn);
                    r.context_menu(|ui| crate::ux::favorite_menu(ui, app, *a));
                    if sel {
                        r.scroll_to_me(None);
                    }
                    if r.clicked() || (sel && enter && en) {
                        run = Some(*a);
                    }
                }
                for (k, i) in addon_hits.iter().enumerate() {
                    let sel = list.len() + k == app.ui_state.palette_sel;
                    let a = &app.script.addons[*i];
                    let r = ui.add(egui::Button::selectable(sel, format!("[+] {}", a.name)));
                    let r = if a.description.is_empty() { r } else { r.on_hover_text(a.description.clone()) };
                    if sel {
                        r.scroll_to_me(None);
                    }
                    if r.clicked() || (sel && enter) {
                        run_addon = Some(*i);
                    }
                }
                if list.is_empty() && addon_hits.is_empty() {
                    ui.label(RichText::new(tr("Nothing found")).weak());
                }
            });
        });
    if run.is_some() || run_addon.is_some() || !keep {
        ctx.memory_mut(|memory| memory.surrender_focus(search_id));
    }
    if let Some(i) = run_addon {
        crate::ui_script::run_addon(app, i);
        keep = false;
    }
    if let Some(a) = run {
        a.run(app, ctx);
        keep = false;
    }
    if keep && app.ui_state.palette.is_none() {
        app.ui_state.palette = Some(q);
    }
}

/// Options shown before exporting FBX / USD: what to include, scale and up axis.
fn export_options_window(app: &mut App, ctx: &egui::Context) {
    use atlas_core::io::scene_export::UpAxis;
    let Some(ext) = app.ui_state.export_for else { return };
    let mut open = true;
    let mut go = false;
    let mut cancel = false;
    let h = if app.prefs.touch { app.prefs.touch_button_size } else { 30.0 };
    let win = egui::Window::new(tr("Export options")).open(&mut open).resizable(false).collapsible(false);
    crate::ui::shell::mobile_constrain_compact_dialog(ctx, win).show(ctx, |ui| {
        ui.spacing_mut().interact_size.y = h.min(44.0);
        let o = &mut app.ui_state.export;
        ui.checkbox(&mut o.selection_only, tr("Selection only"));
        ui.checkbox(&mut o.apply_modifiers, tr("Apply modifiers"));
        ui.checkbox(&mut o.animation, tr("Animation"));
        ui.horizontal(|ui| {
            ui.label(tr("Scale"));
            recessed_drag_value(ui, |ui| {
                ui.add(egui::DragValue::new(&mut o.scale).update_while_editing(false).speed(0.01).range(0.0001..=10000.0))
            });
        });
        ui.horizontal(|ui| {
            ui.label(tr("Up axis"));
            ui.selectable_value(&mut o.up, UpAxis::Y, "Y");
            ui.selectable_value(&mut o.up, UpAxis::Z, "Z");
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if crate::ui::primitives::primary_cta(ui, Some(Icon::Save), tr("Export..."), egui::Vec2::new(120.0, h.min(44.0))).clicked() {
                go = true;
            }
            if crate::ui::primitives::secondary_button(ui, None, tr("Cancel"), egui::Vec2::new(90.0, h.min(44.0))).clicked() {
                cancel = true;
            }
        });
    });
    if go {
        app.ui_state.export_for = None;
        app.export_dialog(ext);
    } else if cancel || !open {
        app.ui_state.export_for = None;
    }
}

/// GLB export options: what to include, then the file dialog.
fn glb_export_window(app: &mut App, ctx: &egui::Context) {
    let Some(mut o) = app.ui_state.glb_dialog.take() else { return };
    let mut open = true;
    let mut go = false;
    let mut cancel = false;
    let win = egui::Window::new(tr("Export glTF (.glb)")).open(&mut open).default_width(380.0).resizable(false).collapsible(false);
    crate::ui::shell::mobile_constrain_compact_dialog(ctx, win).show(ctx, |ui| {
        ui.checkbox(&mut o.selection_only, tr("Selection only"));
        ui.checkbox(&mut o.apply_modifiers, tr("Apply modifiers"));
        ui.checkbox(&mut o.animation, tr("Include animation"));
        ui.add_enabled_ui(o.animation, |ui| {
            ui.horizontal(|ui| {
                ui.label(tr("Frame range"));
                recessed_drag_value(ui, |ui| {
                    ui.add(egui::DragValue::new(&mut o.frame_start).update_while_editing(false).prefix(format!("{} ", tr("Start"))))
                });
                recessed_drag_value(ui, |ui| {
                    ui.add(egui::DragValue::new(&mut o.frame_end).update_while_editing(false).prefix(format!("{} ", tr("End"))))
                });
            });
        });
        o.frame_end = o.frame_end.max(o.frame_start);
        ui.add(egui::Label::new(RichText::new(tr("Cameras, lights and parents are kept. Animation is sampled once per frame.")).weak().small()).wrap());
        ui.separator();
        ui.horizontal(|ui| {
            go = crate::ui::primitives::primary_cta(ui, Some(Icon::Save), tr("Export"), egui::Vec2::ZERO).clicked();
            cancel = crate::ui::primitives::secondary_button(ui, None, tr("Cancel"), egui::Vec2::ZERO).clicked();
        });
    });
    if go {
        app.ui_state.glb_opts = Some(o);
        app.export_dialog("glb");
    } else if open && !cancel {
        app.ui_state.glb_dialog = Some(o);
    }
}

/// The manual (searchable topics) and the shortcut list (hidden on touch devices).
fn help_ui(app: &mut App, ui: &mut egui::Ui) {
    let is_touch = crate::ui::shell::is_touch_ui(ui.ctx());
    if is_touch && app.ui_state.help_tab == 1 {
        app.ui_state.help_tab = 0;
    }
    ui.horizontal_wrapped(|ui| {
        ui.selectable_value(&mut app.ui_state.help_tab, 0, tr("Manual"));
        if !is_touch {
            ui.selectable_value(&mut app.ui_state.help_tab, 1, tr("Shortcuts"));
        }
        let search_w = if is_touch {
            (ui.available_width() - 48.0).clamp(100.0, 220.0)
        } else {
            200.0
        };
        ui.add(egui::TextEdit::singleline(&mut app.ui_state.help_filter).hint_text(tr("Search the help")).desired_width(search_w));
        if !app.ui_state.help_filter.is_empty()
            && crate::ui::primitives::icon_button(ui, Some(Icon::Close), "", false, egui::Vec2::splat(28.0))
                .on_hover_text(tr("Clear filter"))
                .clicked()
        {
            app.ui_state.help_filter.clear();
        }
    });
    ui.separator();
    if app.ui_state.help_tab == 1 && !is_touch {
        shortcut_list(app, ui);
        return;
    }
    if is_touch && app.ui_state.help_filter.is_empty() {
        ui.label(
            RichText::new(tr("Touch gestures: 1-finger drag orbits, 2-finger drag pans, pinch zooms, press and hold opens the menu."))
                .color(tokens::of(ui).ink_secondary),
        );
        ui.separator();
    }
    let lang = app.prefs.lang;
    let hits = atlas_core::help::search(&app.ui_state.help_filter, lang);
    if hits.is_empty() {
        if is_touch {
            ui.label(tr("No help topic matches. Try another word, or use Search in the menu."));
        } else {
            ui.label(tr("No help topic matches. Try another word, or search commands with F3."));
        }
        return;
    }
    if !hits.iter().any(|(t, _)| t.id == app.ui_state.help_topic) {
        app.ui_state.help_topic = hits[0].0.id.to_string();
    }
    let narrow = ui.available_width() < 460.0;
    let mut pick: Option<&'static str> = None;
    let list = |ui: &mut egui::Ui, current: &str, pick: &mut Option<&'static str>| {
        for (t, _) in &hits {
            if ui.selectable_label(current == t.id, t.title(lang)).clicked() {
                *pick = Some(t.id);
            }
        }
    };
    let current = app.ui_state.help_topic.clone();
    if narrow {
        egui::ComboBox::from_id_salt("help_topic").width(ui.available_width() - 8.0).selected_text(atlas_core::help::topic(&current).map(|t| t.title(lang)).unwrap_or("")).show_ui(ui, |ui| list(ui, &current, &mut pick));
        ui.separator();
        help_body(ui, &current, lang);
    } else {
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(160.0);
                egui::ScrollArea::vertical().id_salt("help_list").show(ui, |ui| list(ui, &current, &mut pick));
            });
            ui.separator();
            ui.vertical(|ui| help_body(ui, &current, lang));
        });
    }
    if let Some(p) = pick {
        app.ui_state.help_topic = p.to_string();
    }
}

fn help_body(ui: &mut egui::Ui, id: &str, lang: Lang) {
    let Some(t) = atlas_core::help::topic(id) else { return };
    egui::ScrollArea::vertical().id_salt("help_body").show(ui, |ui| {
        ui.heading(RichText::new(t.title(lang)).color(tokens::of(ui).accent));
        for line in t.body(lang).lines() {
            if let Some(h) = line.strip_prefix("# ") {
                ui.add_space(4.0);
                ui.label(RichText::new(h).strong());
            } else {
                ui.add(egui::Label::new(line).wrap());
            }
        }
    });
}

fn shortcut_list(app: &mut App, ui: &mut egui::Ui) {
    let filter = app.ui_state.help_filter.to_lowercase();
    egui::ScrollArea::vertical().show(ui, |ui| {
        egui::Grid::new("keys").striped(true).num_columns(2).show(ui, |ui| {
            for a in Act::all() {
                let sc = a.shortcut_text();
                let label = tr(a.label());
                if sc.is_empty() || !(label.to_lowercase().contains(&filter) || a.label().to_lowercase().contains(&filter)) {
                    continue;
                }
                ui.label(RichText::new(sc).monospace().strong());
                ui.label(format!("{} {label}", a.icon()));
                ui.end_row();
            }
            for (k, d) in [
                ("Middle drag", "Orbit the view"),
                ("Shift + Middle drag", "Pan the view"),
                ("Alt + Left drag", "Orbit (no middle button)"),
                ("Right drag", "Pan the view"),
                ("Wheel / pinch", "Zoom"),
                ("Double-click", "Edit the object under the mouse"),
                ("Ctrl (while moving)", "Snap to steps"),
            ] {
                ui.label(RichText::new(tr(k)).monospace().strong());
                ui.label(tr(d));
                ui.end_row();
            }
        });
    });
}

/// «Quick Save», «Save Image…», «Render Again» and the picture size.
fn render_result_buttons(ui: &mut egui::Ui, app: &mut App, size: egui::Vec2) {
    if crate::ui::primitives::primary_cta(ui, Some(Icon::Save), tr("Quick Save"), size)
        .on_hover_text(tr("Save immediately into the renders folder"))
        .clicked()
    {
        app.quick_save_render();
    }
    if crate::ui::primitives::secondary_button(ui, Some(Icon::Save), tr("Save Image..."), size).clicked() {
        app.save_render();
    }
    if crate::ui::primitives::secondary_button(ui, Some(Icon::Render), tr("Render Again"), size).clicked() {
        app.start_render(false);
    }
    if let Some((w, h, _)) = &app.render_image {
        ui.label(RichText::new(format!("{w} x {h}")).weak());
    }
}

/// The rendered picture, as large as fits in `max` (never upscaled), with a
/// checkerboard behind it when the render is transparent.
fn render_result_image(ui: &mut egui::Ui, app: &App, max: egui::Vec2) {
    let Some(tex) = &app.render_tex else { return };
    let s = tex.size_vec2();
    let k = (max.x / s.x).min(max.y / s.y).min(1.0);
    let (rect, _) = ui.allocate_exact_size(s * k, egui::Sense::hover());
    if app.scene.render.transparent {
        let cell = 12.0;
        let cols = (rect.width() / cell).ceil() as i32;
        let rows = (rect.height() / cell).ceil() as i32;
        let p = ui.painter_at(rect);
        for r in 0..rows {
            for c in 0..cols {
                let col = if (r + c) % 2 == 0 { egui::Color32::from_gray(88) } else { egui::Color32::from_gray(58) };
                let cr = egui::Rect::from_min_size(
                    egui::Pos2::new(rect.min.x + c as f32 * cell, rect.min.y + r as f32 * cell),
                    egui::Vec2::splat(cell),
                );
                p.rect_filled(cr, 0.0, col);
            }
        }
    }
    ui.painter().image(tex.id(), rect, egui::Rect::from_min_max(egui::Pos2::ZERO, egui::Pos2::new(1.0, 1.0)), egui::Color32::WHITE);
}
