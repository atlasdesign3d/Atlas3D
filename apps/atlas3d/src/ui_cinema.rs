//! Cinematic camera tools: procedural shake, Look At and Follow. The data
//! and math live in `atlas_core::camera_fx` / `constraints`; the scene adds
//! them when it is evaluated, so stored keys are never touched.

use crate::app::App;
use crate::ui::primitives::{disclosure, prop_row, secondary_button, toggle_row};
use crate::ui::scrub::{elastic_scrub, elastic_scrub_u32, elastic_scrub_w, elastic_vec3};
use crate::ui::tokens::{self, space};
use atlas_core::camera_fx::{Shake, ShakeStyle, KEY_SHAKE_INTENSITY, KEY_SHAKE_SPEED};
use atlas_core::constraints::{self, Follow};
use atlas_core::i18n::tr;
use atlas_core::scene::{ObjId, ObjKind};
use eframe::egui::{self, RichText, Vec2};

// ------------------------------------------------------------------ commands

impl App {
    /// Selected objects, or the scene camera when nothing is selected.
    fn rig_targets(&self) -> Vec<ObjId> {
        if self.selection.is_empty() {
            self.scene.active_camera.into_iter().collect()
        } else {
            self.selection.clone()
        }
    }

    /// One-click shake preset (`None` = remove the shake).
    pub fn set_shake(&mut self, style: Option<ShakeStyle>) {
        let ids = self.rig_targets();
        if ids.is_empty() {
            self.toast(tr("Select an object or add a camera first"));
            return;
        }
        let frame = self.frame.round();
        for id in ids {
            if let Some(o) = self.scene.get_mut(id) {
                o.shake = match style {
                    Some(s) => Shake { seed: o.shake.seed, ..Shake::preset(s, frame) },
                    None => Shake { intensity: 0.0, ..o.shake },
                };
            }
        }
        self.label("Camera Shake");
        self.toast(match style {
            Some(ShakeStyle::Explosion) => tr("Explosion shake starts on this frame"),
            Some(_) => tr("Shake added: play the timeline to see it"),
            None => tr("Shake removed"),
        });
    }

    /// The scene camera looks at (or follows) the active object.
    pub fn camera_rig_to_active(&mut self, follow: bool) {
        let (Some(cam), Some(target)) = (self.scene.active_camera, self.active()) else { return };
        if cam == target {
            return;
        }
        if constraints::would_loop(&self.scene, cam, target) {
            self.toast(tr("That would make a loop: the object already depends on the camera"));
            return;
        }
        let offset = self.scene.world_matrix(cam).w_axis.truncate() - self.scene.world_matrix(target).w_axis.truncate();
        let name = self.scene.get(target).map(|o| o.name.clone()).unwrap_or_default();
        if let Some(c) = self.scene.get_mut(cam) {
            if follow {
                c.follow = Some(Follow { target, offset });
            } else {
                c.look_at = Some(target);
            }
        }
        self.label(if follow { "Follow" } else { "Look At" });
        let msg = if follow { tr("The camera travels with") } else { tr("The camera always looks at") };
        self.toast(format!("{msg} \"{name}\""));
    }

    pub fn clear_look_follow(&mut self) {
        for id in self.rig_targets() {
            if let Some(o) = self.scene.get_mut(id) {
                o.look_at = None;
                o.follow = None;
            }
        }
        self.label("Clear Look At / Follow");
    }
}

// ------------------------------------------------------------------ panel

/// "Camera Motion" section of the Object tab (collapsed by default unless Camera or active).
pub fn cinema_props(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    let Some(o) = app.scene.get(id).cloned() else { return };
    let is_cam = matches!(o.kind, ObjKind::Camera(_));
    let has_rig = constraints::has_rig(&o);
    let badge = if has_rig { Some(tr("Active")) } else { None };
    disclosure(ui, ("cinema", id), tr("Camera Motion"), is_cam || has_rig, badge, |ui| {
        let t = tokens::of(ui);
        let mut obj = o.clone();
        let frame = app.frame.round();
        let mut key: Option<&str> = None;

        // Shake: presets are one click; sliders only when it is on.
        ui.label(RichText::new(tr("Shake")).color(t.ink_secondary));
        ui.horizontal_wrapped(|ui| {
            if ui.selectable_label(!obj.shake.is_on(), tr("Off")).clicked() {
                obj.shake.intensity = 0.0;
            }
            for s in ShakeStyle::ALL {
                let on = obj.shake.is_on() && obj.shake.style == s;
                if ui.selectable_label(on, tr(s.name())).on_hover_text(tr(s.tip())).clicked() {
                    obj.shake = Shake { seed: obj.shake.seed, ..Shake::preset(s, frame) };
                }
            }
        });
        if obj.shake.is_on() {
            let key_tip = tr("Insert a keyframe for this property on the current frame");
            let slot_i = crate::panels::key_slot(&o, &[KEY_SHAKE_INTENSITY], frame);
            if prop_row(ui, Some(slot_i), key_tip, |ui, w| {
                elastic_scrub_w(ui, ("shake_int", id), tr("Intensity"), &mut obj.shake.intensity, 0.0, 3.0, 0.02, "", false, Some(w));
            }) {
                key = Some(KEY_SHAKE_INTENSITY);
            }
            let slot_s = crate::panels::key_slot(&o, &[KEY_SHAKE_SPEED], frame);
            if prop_row(ui, Some(slot_s), key_tip, |ui, w| {
                elastic_scrub_w(ui, ("shake_spd", id), tr("Speed"), &mut obj.shake.speed, 0.1, 4.0, 0.05, "", false, Some(w));
            }) {
                key = Some(KEY_SHAKE_SPEED);
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Variation")).color(t.ink_secondary));
                ui.add(egui::DragValue::new(&mut obj.shake.seed).update_while_editing(false).range(0..=9999))
                    .on_hover_text(tr("Another number gives another, repeatable motion"));
            });
            if obj.shake.style == ShakeStyle::Explosion {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tr("Blast frame")).color(t.ink_secondary));
                    ui.add(egui::DragValue::new(&mut obj.shake.start).update_while_editing(false).speed(1.0));
                    if secondary_button(ui, None, tr("This frame"), Vec2::ZERO).clicked() {
                        obj.shake.start = frame;
                    }
                });
            }
        }

        // Look At / Follow pickers.
        ui.add_space(space::XS);
        let candidates: Vec<(ObjId, String)> = app
            .scene
            .objects
            .iter()
            .filter(|c| c.id != id && !constraints::would_loop(&app.scene, id, c.id))
            .map(|c| (c.id, c.name.clone()))
            .collect();
        let name_of = |tid: Option<ObjId>| {
            tid.and_then(|tid| app.scene.get(tid))
                .map(|c| c.name.clone())
                .unwrap_or_else(|| tr("None").to_string())
        };
        let mut follow_pick: Option<Option<ObjId>> = None;
        egui::Grid::new(("rig", id)).num_columns(2).spacing([space::SM, space::XS]).show(ui, |ui| {
            ui.label(RichText::new(tr("Look at")).color(t.ink_secondary));
            egui::ComboBox::from_id_salt(("look_at", id)).selected_text(name_of(obj.look_at)).show_ui(ui, |ui| {
                ui.selectable_value(&mut obj.look_at, None, tr("None"));
                for (cid, n) in &candidates {
                    ui.selectable_value(&mut obj.look_at, Some(*cid), n);
                }
            });
            ui.end_row();
            ui.label(RichText::new(tr("Follow")).color(t.ink_secondary));
            let current = obj.follow.map(|f| f.target);
            egui::ComboBox::from_id_salt(("follow", id)).selected_text(name_of(current)).show_ui(ui, |ui| {
                if ui.selectable_label(current.is_none(), tr("None")).clicked() {
                    follow_pick = Some(None);
                }
                for (cid, n) in &candidates {
                    if ui.selectable_label(current == Some(*cid), n).clicked() {
                        follow_pick = Some(Some(*cid));
                    }
                }
            });
            ui.end_row();
        });
        let here = app.scene.world_matrix(id).w_axis.truncate();
        let offset_to = |tid: ObjId| here - app.scene.world_matrix(tid).w_axis.truncate();
        match follow_pick {
            Some(Some(tid)) => obj.follow = Some(Follow { target: tid, offset: offset_to(tid) }),
            Some(None) => obj.follow = None,
            None => {}
        }
        if let Some(f) = &mut obj.follow {
            ui.label(RichText::new(tr("Offset")).color(t.ink_secondary));
            elastic_vec3(ui, ("follow_off", id), &mut f.offset, 0.05, " m", None);
            if secondary_button(ui, None, tr("Keep current distance"), Vec2::ZERO)
                .on_hover_text(tr("Use where it is now as the offset"))
                .clicked()
            {
                f.offset = offset_to(f.target);
            }
        }
        ui.label(RichText::new(tr("Shake, Look At and Follow are added when the scene plays or renders: your keys stay as they are.")).color(t.ink_muted).small());

        if obj.shake != o.shake || obj.look_at != o.look_at || obj.follow != o.follow {
            if let Some(target_obj) = app.scene.get_mut(id) {
                target_obj.shake = obj.shake;
                target_obj.look_at = obj.look_at;
                target_obj.follow = obj.follow;
            }
            app.label("Camera Motion");
        }
        if let Some(k) = key {
            app.key_property(id, &[k]);
        }
    });
}

// ------------------------------------------------------------------ lights: gobo + flicker

/// "Light effects" section of a light: gobo pattern (spots) and flicker.
pub fn light_fx_props(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    use atlas_core::cinema::{FlickerStyle, Gobo};
    use atlas_core::scene::LightKind;
    let Some(o) = app.scene.get(id) else { return };
    let ObjKind::Light(l) = &o.kind else { return };
    let spot = l.kind == LightKind::Spot;
    let old = o.light_fx;
    let mut fx = old;
    let active = !old.is_default();
    let badge = if active { Some(tr("Active")) } else { None };
    disclosure(ui, ("lightfx", id), tr("Light effects"), active, badge, |ui| {
        let t = tokens::of(ui);
        ui.label(RichText::new(tr("Gobo")).color(t.ink_secondary))
            .on_hover_text(tr("A cut-out in front of the spotlight: the light throws its shape"));
        if spot {
            ui.horizontal_wrapped(|ui| {
                for g in Gobo::ALL {
                    if ui.selectable_label(fx.gobo == g, tr(g.name())).on_hover_text(tr(g.tip())).clicked() {
                        fx.gobo = g;
                    }
                }
            });
            if fx.gobo != Gobo::None {
                elastic_scrub(ui, ("gobo_rot", id), tr("Turn"), &mut fx.gobo_rotation, -180.0, 180.0, 1.0, " deg", false);
                elastic_scrub(ui, ("gobo_scl", id), tr("Pattern size"), &mut fx.gobo_scale, 0.3, 4.0, 0.05, "", false)
                    .on_hover_text(tr("Bigger = more, smaller repeats"));
            }
        } else {
            ui.label(RichText::new(tr("Gobos work on Spot lights: change the type above.")).color(t.ink_muted).small());
        }
        ui.add_space(space::XS);
        toggle_row(ui, tr("Flicker"), &mut fx.flicker.on)
            .on_hover_text(tr("The light strength wobbles over time (when playing and rendering)"));
        if fx.flicker.on {
            ui.horizontal_wrapped(|ui| {
                for s in FlickerStyle::ALL {
                    if ui.selectable_label(fx.flicker.style == s, tr(s.name())).on_hover_text(tr(s.tip())).clicked() {
                        fx.flicker.style = s;
                    }
                }
            });
            elastic_scrub(ui, ("flk_amt", id), tr("Amount"), &mut fx.flicker.amount, 0.0, 1.0, 0.02, "", false);
            elastic_scrub(ui, ("flk_spd", id), tr("Speed"), &mut fx.flicker.speed, 0.5, 20.0, 0.2, "", false);
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Variation")).color(t.ink_secondary));
                ui.add(egui::DragValue::new(&mut fx.flicker.seed).update_while_editing(false).range(0..=9999))
                    .on_hover_text(tr("Another number gives another, repeatable motion"));
            });
        }
    });
    if fx != old {
        if let Some(t_obj) = app.scene.get_mut(id) {
            t_obj.light_fx = fx;
        }
        app.label("Light Effects");
    }
}

// ------------------------------------------------------------------ progressive render

/// "Progressive render" block of the Render tab.
pub fn progressive_props(app: &mut App, ui: &mut egui::Ui) {
    let t = tokens::of(ui);
    let old = app.scene.progressive;
    let mut p = old;
    ui.add_space(space::SM);
    ui.label(RichText::new(tr("Progressive render")).color(t.ink_primary))
        .on_hover_text(tr("Several passes averaged into one image: smoother edges, real depth of field and motion blur"));
    ui.horizontal_wrapped(|ui| {
        for (name, n) in [("Off", 1), ("Quick", 8), ("Good", 32), ("Best", 128)] {
            if ui.selectable_label(p.passes == n, tr(name)).clicked() {
                p.passes = n;
            }
        }
    });
    elastic_scrub_u32(ui, "prog_passes", tr("Passes"), &mut p.passes, 1, atlas_core::cinema::Progressive::MAX_PASSES, "");
    if p.is_on() {
        toggle_row(ui, tr("Depth of field from the lens"), &mut p.lens)
            .on_hover_text(tr("Uses the camera's Depth of Field settings"));
        toggle_row(ui, tr("Motion blur"), &mut p.motion);
        if p.motion {
            elastic_scrub(ui, "prog_shutter", tr("Shutter (frames)"), &mut p.shutter, 0.05, 2.0, 0.05, "", false);
        }
        ui.label(RichText::new(tr("You see the image build up pass by pass: press Stop to keep what is ready.")).color(t.ink_muted).small());
    }
    if p != old {
        app.scene.progressive = p;
        app.label("Render Settings");
    }
}
