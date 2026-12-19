//! Quick character animation panel: hand sliders, pose library, walk/run
//! generator (armature) and quick facial mixes (mesh with shape keys).
use crate::app::App;
use crate::panels::act_button;
use crate::actions::Act;
use atlas_core::i18n::tr;
use atlas_core::quickchar::{self, BuiltinPose, Face, HandPose, Humanoid, PoseSlider, WalkParams};
use atlas_core::scene::{ObjId, ObjKind, Object};
use eframe::egui::{self, RichText};

/// Settings kept between frames (not saved in the scene).
#[derive(Clone, Debug)]
pub struct QuickUi {
    /// 0 = left, 1 = right, 2 = both.
    pub hand_side: usize,
    pub hands: [HandPose; 2],
    pub walk: WalkParams,
    pub slider_name: String,
}

impl Default for QuickUi {
    fn default() -> Self {
        Self { hand_side: 2, hands: [HandPose::default(); 2], walk: WalkParams::walk(1, 120, 24), slider_name: "Slider".into() }
    }
}

impl App {
    pub fn add_human_rig(&mut self) {
        self.set_object_mode();
        let mut o = Object::new(0, "Human Skeleton", ObjKind::Armature(quickchar::human_armature()));
        o.location = self.scene.cursor;
        let id = self.scene.add(o);
        self.select_only(id);
        self.frame_selected();
        self.label("Add Human Skeleton");
        self.toast(tr("Human skeleton added: open the Data tab for hand sliders, poses and the walk generator"));
    }

    /// Four-legged animal skeleton. With a model selected it is stretched
    /// to the model's size and turned along its longest side.
    pub fn add_animal_rig(&mut self) {
        use atlas_core::glam::Vec3;
        let meshes: Vec<ObjId> = self.selection.iter().copied().filter(|id| self.scene.get(*id).is_some_and(|o| o.mesh().is_some())).collect();
        self.set_object_mode();
        let fit = if meshes.is_empty() { None } else { self.bounds_of(&meshes) };
        let (size, location, along_x) = match fit {
            Some((lo, hi)) => {
                let d = hi - lo;
                let along_x = d.x > d.y * 1.15;
                let (w, l) = if along_x { (d.y, d.x) } else { (d.x, d.y) };
                let size = Vec3::new(w.max(0.05), l.max(0.1), d.z.max(0.1));
                // The skeleton runs from −0.7 to +0.84 of the default length:
                // centre it on the model.
                let shift = 0.07 * size.y / quickchar::QUADRUPED_SIZE.y;
                let c = (lo + hi) * 0.5;
                let location = if along_x { Vec3::new(c.x + shift, c.y, lo.z) } else { Vec3::new(c.x, c.y - shift, lo.z) };
                (size, location, along_x)
            }
            None => (quickchar::QUADRUPED_SIZE, self.scene.cursor, false),
        };
        let mut o = Object::new(0, "Animal Skeleton", ObjKind::Armature(quickchar::quadruped_armature(size)));
        o.location = location;
        if along_x {
            o.rotation.z = 90.0;
        }
        let id = self.scene.add(o);
        self.select_only(id);
        self.frame_selected();
        self.label("Add Animal Skeleton");
        self.toast(if fit.is_some() {
            tr("Animal skeleton fitted to the model: adjust the bones in Edit Mode, then parent the model with automatic weights")
        } else {
            tr("Animal skeleton added: select a model first to fit it to its size")
        });
    }

    pub fn generate_walk(&mut self) {
        let Some(id) = self.active_armature_id() else { return };
        let mut p = self.rig_ui.quick.walk;
        (p.start, p.end, p.fps) = (self.scene.frame_start, self.scene.frame_end, self.scene.fps);
        let Some(o) = self.scene.get_mut(id) else { return };
        match quickchar::generate_walk(o, &p) {
            Some(n) => {
                let end = p.end.max(p.start + p.cycle_frames().ceil() as i32);
                self.scene.frame_end = self.scene.frame_end.max(end);
                self.label("Generate Walk");
                self.commit();
                self.toast(format!("{}: {n}", tr("Walk keys written on the timeline, bones")));
            }
            None => self.toast(tr("No legs found: name the bones like UpperLeg.L or add a Human Skeleton")),
        }
    }

    pub fn clear_walk(&mut self) {
        let Some(id) = self.active_armature_id() else { return };
        let n = self.scene.get_mut(id).map_or(0, quickchar::clear_walk);
        self.label("Clear Walk Keys");
        self.commit();
        self.toast(if n > 0 { tr("Walk keys removed") } else { tr("There are no walk keys") });
    }

    pub fn save_pose_slider(&mut self) {
        let Some(id) = self.active_armature_id() else { return };
        let name = self.rig_ui.quick.slider_name.clone();
        let bones = self.pose_targets();
        let only = (!self.pose_sel.is_empty()).then_some(bones.as_slice());
        let meshes = self.bound_meshes(id);
        let slider = {
            let Some(arm) = self.scene.get(id).and_then(|o| o.armature()) else { return };
            let shapes = meshes.first().and_then(|m| self.scene.get(*m)).map(|o| &o.shape_keys);
            PoseSlider::capture(&name, arm, shapes, only)
        };
        match slider {
            Some(s) => {
                if let Some(o) = self.scene.get_mut(id) {
                    o.quick.sliders.retain(|x| x.name != s.name);
                    o.quick.sliders.push(s);
                }
                self.label("Save Pose Slider");
                self.commit();
            }
            None => self.toast(tr("Pose the bones (or set shape keys) first, then save the slider")),
        }
    }

    /// Meshes skinned to this armature.
    fn bound_meshes(&self, arm: ObjId) -> Vec<ObjId> {
        self.scene.objects.iter().filter(|o| o.skin.as_ref().is_some_and(|s| s.armature == arm)).map(|o| o.id).collect()
    }

    fn set_hand(&mut self, id: ObjId, side: usize) {
        let p = self.rig_ui.quick.hands[side.min(1)];
        if let Some(arm) = self.scene.get_mut(id).and_then(|o| o.armature_mut()) {
            let hm = Humanoid::detect(arm);
            quickchar::apply_hand(arm, &hm, side, &p);
        }
    }

    fn key_hand(&mut self, id: ObjId, side: usize) {
        let (f, interp) = (self.frame.round(), self.interp);
        let Some(o) = self.scene.get_mut(id) else { return };
        let Some(arm) = o.armature() else { return };
        let hm = Humanoid::detect(arm);
        let paths: Vec<String> = hm.fingers.iter().filter(|b| b.side == side).flat_map(|b| (0..3).map(move |a| format!("bone.{}.rotation.{a}", b.bone))).collect();
        let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
        o.key_props(&refs, f, interp);
    }
}

pub fn armature_quick_panel(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    let Some(arm) = app.scene.get(id).and_then(|o| o.armature()) else { return };
    let hm = Humanoid::detect(arm);
    ui.separator();
    ui.label(RichText::new(format!("🏃 {}", tr("Quick Character"))).strong());
    if !hm.has_legs() && hm.fingers.is_empty() && hm.hips.is_none() {
        ui.label(RichText::new(tr("Name the bones like UpperLeg.L / Hand.L / Index1.L, or use Add > Human Skeleton.")).weak());
    }
    hands_section(app, ui, id, &hm);
    poses_section(app, ui, id, &hm);
    walk_section(app, ui, &hm);
}

fn hands_section(app: &mut App, ui: &mut egui::Ui, id: ObjId, hm: &Humanoid) {
    egui::CollapsingHeader::new(tr("Hand Sliders")).id_salt("qc_hands").default_open(true).show(ui, |ui| {
        if hm.fingers.is_empty() {
            ui.label(RichText::new(tr("No fingers found in this rig.")).weak());
            return;
        }
        ui.horizontal(|ui| {
            for (i, name) in [("Left", 0), ("Right", 1), ("Both", 2)].map(|(n, i)| (i, n)) {
                if ui.selectable_label(app.rig_ui.quick.hand_side == i, tr(name)).clicked() {
                    app.rig_ui.quick.hand_side = i;
                }
            }
        });
        let side = app.rig_ui.quick.hand_side;
        let src = side.min(1);
        let mut p = app.rig_ui.quick.hands[src];
        let before = p;
        let rows: [(&str, &str, &mut f32); 5] = [
            ("Close", "Curl all fingers", &mut p.close),
            ("Spread", "Fan the fingers apart", &mut p.spread),
            ("Fist", "Closed fingers with the thumb wrapped", &mut p.fist),
            ("Relax", "Natural half-curled hand", &mut p.relax),
            ("Open", "Stretched, spread open hand", &mut p.open),
        ];
        let w = 130.0;
        for (name, tip, v) in rows {
            ui.horizontal(|ui| {
                ui.spacing_mut().slider_width = w;
                ui.add(egui::Slider::new(v, 0.0..=1.0).text(tr(name))).on_hover_text(tr(tip));
            });
        }
        egui::CollapsingHeader::new(tr("Per Finger")).id_salt("qc_fingers").show(ui, |ui| {
            for (i, name) in ["Thumb", "Index", "Middle", "Ring", "Pinky"].into_iter().enumerate() {
                ui.spacing_mut().slider_width = w;
                ui.add(egui::Slider::new(&mut p.fingers[i], -0.3..=1.0).text(tr(name)));
            }
        });
        let reset = ui.button(tr("Reset Hand")).clicked();
        ui.horizontal(|ui| {
            let key = ui.button(tr("Key Hand")).on_hover_text(tr("Insert keys on every finger at the current frame")).clicked();
            if key {
                for s in 0..2 {
                    if side == s || side == 2 {
                        app.key_hand(id, s);
                    }
                }
                app.label("Key Hand");
            }
        });
        if reset {
            p = HandPose::default();
        }
        if p != before || reset {
            for s in 0..2 {
                if side == s || side == 2 {
                    app.rig_ui.quick.hands[s] = p;
                    app.set_hand(id, s);
                    if app.auto_key {
                        app.key_hand(id, s);
                    }
                }
            }
            app.label("Hand Pose");
        }
    });
}

fn poses_section(app: &mut App, ui: &mut egui::Ui, id: ObjId, hm: &Humanoid) {
    egui::CollapsingHeader::new(tr("Pose Library")).id_salt("qc_poses").default_open(true).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            for pose in BuiltinPose::ALL {
                if ui.button(tr(pose.name())).clicked() {
                    let n = app.scene.get_mut(id).and_then(|o| o.armature_mut()).map_or(0, |a| pose.apply(a, hm));
                    if n == 0 {
                        app.toast(tr("No body bones found for this pose"));
                    }
                    app.label(pose.name());
                    app.commit();
                }
            }
        });
        ui.label(RichText::new(tr("Your own sliders")).weak());
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut app.rig_ui.quick.slider_name).desired_width(110.0));
            act_button(ui, app, Act::SavePoseSlider, false);
        });
        ui.label(RichText::new(tr("Pose the selected bones (or all), name it and save: you get a 0–1 slider.")).weak());
        let meshes = app.bound_meshes(id);
        let sliders = app.scene.get(id).map(|o| o.quick.sliders.clone()).unwrap_or_default();
        let mut remove = None;
        let mut changed = None;
        for (i, s) in sliders.iter().enumerate() {
            let mut v = s.value;
            ui.horizontal(|ui| {
                ui.spacing_mut().slider_width = 110.0;
                if ui.add(egui::Slider::new(&mut v, 0.0..=1.0).text(&s.name)).changed() {
                    changed = Some((i, v));
                }
                if ui.small_button("🗑").on_hover_text(tr("Remove")).clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some((i, v)) = changed {
            let s = sliders[i].clone();
            if let Some(o) = app.scene.get_mut(id) {
                s.apply(o.armature_mut(), None, v);
                o.quick.sliders[i].value = v;
            }
            for m in meshes {
                if let Some(o) = app.scene.get_mut(m) {
                    s.apply(None, Some(&mut o.shape_keys), v);
                }
            }
            app.label("Pose Slider");
        }
        if let Some(i) = remove {
            if let Some(o) = app.scene.get_mut(id) {
                o.quick.sliders.remove(i);
            }
            app.label("Remove Pose Slider");
        }
    });
}

fn walk_section(app: &mut App, ui: &mut egui::Ui, hm: &Humanoid) {
    egui::CollapsingHeader::new(tr("Walk Generator")).id_salt("qc_walk").default_open(true).show(ui, |ui| {
        if !hm.has_legs() {
            ui.label(RichText::new(tr("No legs found: name the bones like UpperLeg.L or add a Human Skeleton.")).weak());
        }
        let (fps, start, end) = (app.scene.fps, app.scene.frame_start, app.scene.frame_end);
        let w = &mut app.rig_ui.quick.walk;
        ui.horizontal(|ui| {
            if ui.selectable_label(!w.run, format!("🚶 {}", tr("Walk"))).clicked() {
                *w = WalkParams { travel: w.travel, ..WalkParams::walk(start, end, fps) };
            }
            if ui.selectable_label(w.run, format!("🏃 {}", tr("Run"))).clicked() {
                *w = WalkParams { travel: w.travel, ..WalkParams::run(start, end, fps) };
            }
        });
        ui.spacing_mut().slider_width = 130.0;
        ui.add(egui::Slider::new(&mut w.speed, 0.8..=6.0).text(tr("Speed (steps/s)")));
        ui.add(egui::Slider::new(&mut w.stride, 5.0..=70.0).text(tr("Stride (°)")));
        ui.add(egui::Slider::new(&mut w.bounce, 0.0..=0.15).text(tr("Hip bounce")));
        ui.add(egui::Slider::new(&mut w.arm_swing, 0.0..=80.0).text(tr("Arm swing (°)")));
        ui.checkbox(&mut w.travel, tr("Move forward")).on_hover_text(tr("Also move the hips forward; off = walk in place"));
        ui.label(RichText::new(format!("{}: {start}–{end}", tr("Frame range"))).weak());
        ui.horizontal_wrapped(|ui| {
            act_button(ui, app, Act::GenerateWalk, false);
            act_button(ui, app, Act::ClearWalk, false);
        });
    });
}

/// Quick facial mixes built from shape keys with common names (smile, blink…).
pub fn face_quick_panel(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    let Some(keys) = app.scene.get(id).map(|o| o.shape_keys.clone()) else { return };
    if keys.keys.is_empty() {
        return;
    }
    let faces: Vec<Face> = Face::ALL.into_iter().filter(|f| f.available(&keys)).collect();
    if faces.is_empty() {
        return;
    }
    ui.separator();
    ui.label(RichText::new(format!("☺ {}", tr("Quick Expressions"))).strong());
    ui.horizontal_wrapped(|ui| {
        for f in faces {
            if ui.button(tr(f.name())).clicked() {
                if let Some(o) = app.scene.get_mut(id) {
                    f.apply(&mut o.shape_keys);
                }
                app.label(f.name());
                app.commit();
            }
        }
    });
    ui.label(RichText::new(tr("Built from shape keys named smile, blink, browDown, jawOpen…")).weak());
}
