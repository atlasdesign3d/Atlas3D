//! Cinematic camera tools: procedural shake, Look At and Follow. The data
//! and math live in `atlas_core::camera_fx` / `constraints`; the scene adds
//! them when it is evaluated, so stored keys are never touched.

use crate::app::App;
use atlas_core::camera_fx::{Shake, ShakeStyle, KEY_SHAKE_INTENSITY, KEY_SHAKE_SPEED};
use atlas_core::constraints::{self, Follow};
use atlas_core::i18n::tr;
use atlas_core::scene::{ObjId, ObjKind};
use eframe::egui::{self, RichText};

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
        self.toast(format!("{msg} «{name}»"));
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

/// "Camera Motion" section of the Object tab (open by default on cameras).
pub fn cinema_props(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    let Some(o) = app.scene.get(id).cloned() else { return };
    let is_cam = matches!(o.kind, ObjKind::Camera(_));
    ui.separator();
    let title = format!("🎬 {}", tr("Camera Motion"));
    egui::CollapsingHeader::new(RichText::new(title).strong()).id_salt(("cinema", id)).default_open(is_cam || constraints::has_rig(&o)).show(ui, |ui| {
        let mut obj = o.clone();
        let frame = app.frame.round();
        let mut key: Option<&str> = None;

        // Shake: presets are one click; sliders only when it is on.
        ui.label(RichText::new(tr("Shake")).strong());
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
            egui::Grid::new("shake").num_columns(3).spacing([6.0, 6.0]).show(ui, |ui| {
                ui.label(tr("Intensity"));
                ui.add(egui::Slider::new(&mut obj.shake.intensity, 0.0..=3.0));
                if crate::panels::keyed_button(ui, &o, &[KEY_SHAKE_INTENSITY], frame) {
                    key = Some(KEY_SHAKE_INTENSITY);
                }
                ui.end_row();
                ui.label(tr("Speed"));
                ui.add(egui::Slider::new(&mut obj.shake.speed, 0.1..=4.0));
                if crate::panels::keyed_button(ui, &o, &[KEY_SHAKE_SPEED], frame) {
                    key = Some(KEY_SHAKE_SPEED);
                }
                ui.end_row();
                ui.label(tr("Variation"));
                ui.add(egui::DragValue::new(&mut obj.shake.seed).range(0..=9999)).on_hover_text(tr("Another number gives another, repeatable motion"));
                ui.end_row();
                if obj.shake.style == ShakeStyle::Explosion {
                    ui.label(tr("Blast frame"));
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut obj.shake.start).speed(1.0));
                        if ui.button(tr("This frame")).clicked() {
                            obj.shake.start = frame;
                        }
                    });
                    ui.end_row();
                }
            });
        }

        // Look At / Follow pickers.
        ui.add_space(4.0);
        let candidates: Vec<(ObjId, String)> = app
            .scene
            .objects
            .iter()
            .filter(|c| c.id != id && !constraints::would_loop(&app.scene, id, c.id))
            .map(|c| (c.id, format!("{} {}", c.icon(), c.name)))
            .collect();
        let name_of = |t: Option<ObjId>| {
            t.and_then(|t| app.scene.get(t)).map(|c| c.name.clone()).unwrap_or_else(|| tr("None").to_string())
        };
        let mut follow_pick: Option<Option<ObjId>> = None;
        egui::Grid::new("rig").num_columns(2).spacing([6.0, 6.0]).show(ui, |ui| {
            ui.label(tr("Look at"));
            egui::ComboBox::from_id_salt("look_at").selected_text(name_of(obj.look_at)).show_ui(ui, |ui| {
                ui.selectable_value(&mut obj.look_at, None, tr("None"));
                for (cid, n) in &candidates {
                    ui.selectable_value(&mut obj.look_at, Some(*cid), n);
                }
            });
            ui.end_row();
            ui.label(tr("Follow"));
            let current = obj.follow.map(|f| f.target);
            egui::ComboBox::from_id_salt("follow").selected_text(name_of(current)).show_ui(ui, |ui| {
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
        let offset_to = |t: ObjId| here - app.scene.world_matrix(t).w_axis.truncate();
        match follow_pick {
            Some(Some(t)) => obj.follow = Some(Follow { target: t, offset: offset_to(t) }),
            Some(None) => obj.follow = None,
            None => {}
        }
        if let Some(f) = &mut obj.follow {
            ui.horizontal(|ui| {
                ui.label(tr("Offset"));
                for i in 0..3 {
                    ui.add(egui::DragValue::new(&mut f.offset[i]).speed(0.05).suffix(" m"));
                }
            });
            if ui.button(tr("Keep current distance")).on_hover_text(tr("Use where it is now as the offset")).clicked() {
                f.offset = offset_to(f.target);
            }
        }
        ui.label(RichText::new(tr("Shake, Look At and Follow are added when the scene plays or renders: your keys stay as they are.")).weak());

        if obj.shake != o.shake || obj.look_at != o.look_at || obj.follow != o.follow {
            if let Some(t) = app.scene.get_mut(id) {
                t.shake = obj.shake;
                t.look_at = obj.look_at;
                t.follow = obj.follow;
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
    let title = format!("🎭 {}", tr("Light effects"));
    egui::CollapsingHeader::new(RichText::new(title).strong()).id_salt(("lightfx", id)).default_open(!old.is_default()).show(ui, |ui| {
        ui.label(RichText::new(tr("Gobo")).strong()).on_hover_text(tr("A cut-out in front of the spotlight: the light throws its shape"));
        if spot {
            ui.horizontal_wrapped(|ui| {
                for g in Gobo::ALL {
                    if ui.selectable_label(fx.gobo == g, tr(g.name())).on_hover_text(tr(g.tip())).clicked() {
                        fx.gobo = g;
                    }
                }
            });
            if fx.gobo != Gobo::None {
                egui::Grid::new(("gobo", id)).num_columns(2).spacing([6.0, 6.0]).show(ui, |ui| {
                    ui.label(tr("Turn"));
                    ui.add(egui::Slider::new(&mut fx.gobo_rotation, -180.0..=180.0).suffix("°"));
                    ui.end_row();
                    ui.label(tr("Pattern size"));
                    ui.add(egui::Slider::new(&mut fx.gobo_scale, 0.3..=4.0).logarithmic(true)).on_hover_text(tr("Bigger = more, smaller repeats"));
                    ui.end_row();
                });
            }
        } else {
            ui.label(RichText::new(tr("Gobos work on Spot lights: change the type above.")).weak());
        }
        ui.add_space(4.0);
        ui.checkbox(&mut fx.flicker.on, tr("Flicker")).on_hover_text(tr("The light strength wobbles over time (when playing and rendering)"));
        if fx.flicker.on {
            ui.horizontal_wrapped(|ui| {
                for s in FlickerStyle::ALL {
                    if ui.selectable_label(fx.flicker.style == s, tr(s.name())).on_hover_text(tr(s.tip())).clicked() {
                        fx.flicker.style = s;
                    }
                }
            });
            egui::Grid::new(("flicker", id)).num_columns(2).spacing([6.0, 6.0]).show(ui, |ui| {
                ui.label(tr("Amount"));
                ui.add(egui::Slider::new(&mut fx.flicker.amount, 0.0..=1.0));
                ui.end_row();
                ui.label(tr("Speed"));
                ui.add(egui::Slider::new(&mut fx.flicker.speed, 0.5..=20.0));
                ui.end_row();
                ui.label(tr("Variation"));
                ui.add(egui::DragValue::new(&mut fx.flicker.seed).range(0..=9999)).on_hover_text(tr("Another number gives another, repeatable motion"));
                ui.end_row();
            });
        }
    });
    if fx != old {
        if let Some(t) = app.scene.get_mut(id) {
            t.light_fx = fx;
        }
        app.label("Light Effects");
    }
}

// ------------------------------------------------------------------ progressive render

/// "Progressive render" block of the Render tab.
pub fn progressive_props(app: &mut App, ui: &mut egui::Ui) {
    let old = app.scene.progressive;
    let mut p = old;
    ui.add_space(6.0);
    ui.label(RichText::new(tr("Progressive render")).strong()).on_hover_text(tr("Several passes averaged into one image: smoother edges, real depth of field and motion blur"));
    ui.horizontal_wrapped(|ui| {
        for (name, n) in [("Off", 1), ("Quick", 8), ("Good", 32), ("Best", 128)] {
            if ui.selectable_label(p.passes == n, tr(name)).clicked() {
                p.passes = n;
            }
        }
    });
    ui.add(egui::Slider::new(&mut p.passes, 1..=atlas_core::cinema::Progressive::MAX_PASSES).logarithmic(true).text(tr("Passes")));
    if p.is_on() {
        ui.checkbox(&mut p.lens, tr("Depth of field from the lens")).on_hover_text(tr("Uses the camera's Depth of Field settings"));
        ui.checkbox(&mut p.motion, tr("Motion blur"));
        if p.motion {
            ui.add(egui::Slider::new(&mut p.shutter, 0.05..=2.0).text(tr("Shutter (frames)")));
        }
        ui.label(RichText::new(tr("You see the image build up pass by pass: press Stop to keep what is ready.")).weak());
    }
    if p != old {
        app.scene.progressive = p;
        app.label("Render Settings");
    }
}
