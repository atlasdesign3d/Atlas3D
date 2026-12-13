//! Auto-rig and retargeting panels (issue #18): fit the standard skeleton to
//! a character with a few adjustable markers, then play any imported
//! animation on it. The maths lives in [`atlas_core::autorig`] and
//! [`atlas_core::retarget`].

use crate::actions::Act;
use crate::app::App;
use crate::panels::act_button;
use crate::render::Batch;
use atlas_core::anim::Action;
use atlas_core::autorig::{fit_human, Markers};
use atlas_core::glam::{Mat4, Vec3};
use atlas_core::i18n::tr;
use atlas_core::retarget;
use atlas_core::anim::NamedAction;
use atlas_core::scene::{ObjId, ObjKind, Object};
use eframe::egui::{self, RichText};

/// Settings kept between frames (not saved in the scene).
#[derive(Clone, Debug, Default)]
pub struct AutoRigUi {
    /// Mesh being rigged and its markers (in the mesh's local space).
    pub markers: Option<(ObjId, Markers)>,
    /// Retargeting: the character the animation comes from.
    pub source: Option<ObjId>,
    /// 0 = its current animation, n = saved action n-1 of the project.
    pub source_clip: usize,
}

impl App {
    /// Show the markers on the active mesh (a guess from its size) so they
    /// can be adjusted before the skeleton is made.
    pub fn auto_rig_start(&mut self) {
        let Some(id) = self.active() else { return };
        let markers = self.scene.get(id).and_then(|o| o.mesh()).and_then(|m| Markers::from_mesh(m, Mat4::IDENTITY));
        match markers {
            Some(m) => {
                self.rig_ui.auto.markers = Some((id, m));
                self.toast(tr("Adjust the markers on the Data tab, then press Generate Rig"));
            }
            None => self.toast(tr("Select a character mesh first")),
        }
    }

    pub fn auto_rig_cancel(&mut self) {
        self.rig_ui.auto.markers = None;
    }

    /// Make the skeleton from the markers and bind the mesh to it with
    /// automatic weights, in one undo step.
    pub fn auto_rig_generate(&mut self) {
        let Some((mesh_id, markers)) = self.rig_ui.auto.markers else { return };
        if self.scene.get(mesh_id).and_then(|o| o.mesh()).is_none() {
            self.rig_ui.auto.markers = None;
            return;
        }
        self.set_object_mode();
        let name = format!("{} Rig", self.scene.get(mesh_id).map(|o| o.name.as_str()).unwrap_or("Character"));
        let world = self.scene.world_matrix(mesh_id);
        let mut o = Object::new(0, name, ObjKind::Armature(fit_human(&markers)));
        o.set_local_matrix(world);
        let arm = self.scene.add(o);
        self.parent_mesh_to_armature(mesh_id, arm);
        self.rig_ui.auto.markers = None;
        self.select_only(arm);
        self.label("Auto-Rig Character");
        self.commit();
        self.toast(tr("Rig ready: pose it, paint weights, or retarget an animation onto it"));
    }

    /// Markers and the skeleton they produce, drawn over the mesh.
    pub fn auto_rig_batches(&self) -> Vec<Batch> {
        let Some((id, m)) = self.rig_ui.auto.markers else { return Vec::new() };
        if self.scene.get(id).is_none() {
            return Vec::new();
        }
        let w = self.scene.world_matrix(id);
        let mut lines = Batch { depth_test: false, ..Batch::lines() };
        let size = if self.prefs.touch { 14.0 } else { 10.0 };
        let mut dots = Batch { points: true, point_size: size, depth_test: false, ..Default::default() };
        let arm = fit_human(&m);
        for b in &arm.bones {
            lines.line(w.transform_point3(b.head), w.transform_point3(b.tail), [0.3, 0.9, 0.5, 0.9]);
        }
        for p in m.all_points() {
            dots.point(w.transform_point3(p), [1.0, 0.45, 0.1, 1.0]);
        }
        vec![lines, dots]
    }

    /// Copy the animation of the chosen character onto the active armature.
    pub fn retarget_animation(&mut self) {
        let (Some(dst_id), Some(src_id)) = (self.active_armature_id(), self.rig_ui.auto.source) else { return };
        let clip = self.rig_ui.auto.source_clip;
        let (Some(src), Some(dst)) = (
            self.scene.get(src_id).and_then(|o| o.armature()).cloned(),
            self.scene.get(dst_id).and_then(|o| o.armature()).cloned(),
        ) else {
            self.toast(tr("Choose the character the animation comes from"));
            return;
        };
        let (action, label) = if clip == 0 {
            (self.scene.get(src_id).map(|o| o.action.clone()).unwrap_or_default(), self.scene.get(src_id).map(|o| o.name.clone()).unwrap_or_default())
        } else {
            match self.scene.actions.get(clip - 1) {
                Some(a) if a.bone_names.is_empty() => (a.animation.clone(), a.name.clone()),
                Some(a) => (retarget::remap_bones(&a.animation, &a.bone_names, &src), a.name.clone()),
                None => (Action::default(), String::new()),
            }
        };
        let Some(r) = retarget::retarget(&src, &action, &dst) else {
            self.toast(tr("Nothing to retarget: the source needs bone keys and bones named like the standard skeleton"));
            return;
        };
        let names: Vec<String> = dst.bones.iter().map(|b| b.name.clone()).collect();
        let length = (r.frames as f32 - 1.0).max(1.0);
        let end = retarget::bone_frame_range(&r.action).map_or(0, |x| x.1);
        let target_name = self.scene.get(dst_id).map(|o| o.name.clone()).unwrap_or_default();
        if let Some(o) = self.scene.get_mut(dst_id) {
            o.action.curves.retain(|p, _| !p.starts_with("bone."));
            o.action.curves.extend(r.action.curves.clone());
        }
        let mut shifted = r.action;
        let start = retarget::bone_frame_range(&shifted).map_or(0, |x| x.0);
        for c in shifted.curves.values_mut() {
            for k in &mut c.keys {
                k.frame -= start as f32;
            }
        }
        self.scene.actions.push(NamedAction {
            target: None,
            clip: None,
            name: format!("{label} -> {target_name}"),
            animation: shifted,
            length,
            bone_names: names,
            shape_names: Vec::new(),
        });
        self.scene.frame_end = self.scene.frame_end.max(end);
        self.label("Retarget Animation");
        self.commit();
        self.toast(format!("{}: {}", tr("Animation retargeted, bones matched"), r.mapped));
    }
}

/// Mesh Data tab: the Auto-Rig section.
pub fn auto_rig_panel(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    ui.separator();
    ui.label(RichText::new(tr("Auto-Rig")).strong());
    let active = app.rig_ui.auto.markers.is_some_and(|(m, _)| m == id);
    if !active {
        act_button(ui, app, Act::AutoRigStart, false);
        ui.label(RichText::new(tr("Fits a standard human skeleton to this mesh and skins it.")).weak());
        return;
    }
    ui.label(RichText::new(tr("Drag the orange markers in the viewport or adjust below. The right side mirrors the left.")).weak());
    ui.horizontal(|ui| {
        ui.label(tr("Binding Method"));
        egui::ComboBox::from_id_salt(("autorig_skin_method", id))
            .selected_text(tr(app.rig_ui.skin_method.name()))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut app.rig_ui.skin_method, crate::ui_rig::SkinMethod::GeodesicVoxel, tr("Geodesic Voxel"));
                ui.selectable_value(&mut app.rig_ui.skin_method, crate::ui_rig::SkinMethod::FastDistance, tr("Fast Distance"));
            });
    });
    let mut changed = false;
    if let Some((_, m)) = app.rig_ui.auto.markers.as_mut() {
        for (name, p) in m.points_mut() {
            ui.horizontal(|ui| {
                ui.label(tr(name));
                let mut a = p.to_array();
                for v in a.iter_mut() {
                    changed |= ui.add(egui::DragValue::new(v).update_while_editing(false).speed(0.005).max_decimals(3)).changed();
                }
                *p = Vec3::from_array(a);
            });
        }
        ui.horizontal(|ui| {
            ui.label(tr("Floor"));
            changed |= ui.add(egui::DragValue::new(&mut m.floor).update_while_editing(false).speed(0.005).max_decimals(3)).changed();
            ui.label(tr("Head top"));
            changed |= ui.add(egui::DragValue::new(&mut m.top).update_while_editing(false).speed(0.005).max_decimals(3)).changed();
        });
        if changed {
            m.sanitize();
        }
    }
    ui.horizontal_wrapped(|ui| {
        act_button(ui, app, Act::AutoRigGenerate, false);
        if ui.button(tr("Reset Markers")).clicked() {
            app.auto_rig_start();
        }
        if ui.button(tr("Cancel")).clicked() {
            app.auto_rig_cancel();
        }
    });
}

/// Armature Data tab: copy an animation from another character.
pub fn retarget_panel(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    ui.separator();
    ui.label(RichText::new(tr("Retarget Animation")).strong());
    let others: Vec<(ObjId, String)> =
        app.scene.objects.iter().filter(|o| o.id != id && o.armature().is_some()).map(|o| (o.id, o.name.clone())).collect();
    if others.is_empty() {
        ui.label(RichText::new(tr("Import a character with an animation (FBX, glTF) to copy its movement here.")).weak());
        return;
    }
    let src = app.rig_ui.auto.source.filter(|s| others.iter().any(|o| o.0 == *s));
    app.rig_ui.auto.source = src;
    let shown = src.and_then(|s| others.iter().find(|o| o.0 == s)).map(|o| o.1.clone()).unwrap_or_else(|| tr("Choose...").to_string());
    ui.horizontal(|ui| {
        ui.label(tr("From"));
        egui::ComboBox::from_id_salt("retarget_src").selected_text(shown).show_ui(ui, |ui| {
            for (oid, name) in &others {
                if ui.selectable_label(src == Some(*oid), name).clicked() {
                    app.rig_ui.auto.source = Some(*oid);
                    app.rig_ui.auto.source_clip = 0;
                }
            }
        });
    });
    let Some(src) = app.rig_ui.auto.source else { return };
    let clips: Vec<(usize, String)> = app
        .scene
        .actions
        .iter()
        .enumerate()
        .filter(|(_, a)| a.target.is_none_or(|t| t == src) && !a.animation.is_empty())
        .map(|(i, a)| (i + 1, a.name.clone()))
        .collect();
    let current = if app.rig_ui.auto.source_clip == 0 {
        tr("Current animation").to_string()
    } else {
        clips.iter().find(|c| c.0 == app.rig_ui.auto.source_clip).map(|c| c.1.clone()).unwrap_or_else(|| tr("Current animation").to_string())
    };
    ui.horizontal(|ui| {
        ui.label(tr("Animation"));
        egui::ComboBox::from_id_salt("retarget_clip").selected_text(current).show_ui(ui, |ui| {
            if ui.selectable_label(app.rig_ui.auto.source_clip == 0, tr("Current animation")).clicked() {
                app.rig_ui.auto.source_clip = 0;
            }
            for (i, name) in &clips {
                if ui.selectable_label(app.rig_ui.auto.source_clip == *i, name).clicked() {
                    app.rig_ui.auto.source_clip = *i;
                }
            }
        });
    });
    act_button(ui, app, Act::RetargetAnimation, false);
    ui.label(RichText::new(tr("Bones are matched by role (Hips, UpperArm.L...), so Mixamo-style names work.")).weak());
}
