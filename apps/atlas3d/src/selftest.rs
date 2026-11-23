//! Developer self-check: `ATLAS_SHOT=out.png ATLAS_SETUP=edit cargo run`
//! sets up a state, saves a screenshot of the window and quits. Used to
//! verify the interface without clicking by hand.

use crate::app::App;
use eframe::egui;

pub fn step(app: &mut App, ctx: &egui::Context, frame: u64) {
    let Ok(path) = std::env::var("ATLAS_SHOT") else { return };
    let setup = std::env::var("ATLAS_SETUP").unwrap_or_default();
    ctx.request_repaint();
    if frame == 3 {
        if let Ok(l) = std::env::var("ATLAS_LANG") {
            app.prefs.lang = if l == "es" { atlas_core::i18n::Lang::Es } else { atlas_core::i18n::Lang::En };
            atlas_core::i18n::set_lang(app.prefs.lang);
        }
        if !setup.contains("welcome") {
            app.ui_state.welcome = false;
        }
        for part in setup.split(',') {
            match part {
                "edit" => {
                    app.toggle_edit();
                    app.face_mode = true;
                    app.edit_sel = [4, 5, 6, 7].into_iter().collect();
                }
                "material" => app.shading = crate::render::Shading::Material,
                "mods" => {
                    app.add_primitive(atlas_core::primitives::Primitive::Cube);
                    let id = app.active().unwrap();
                    let o = app.scene.get_mut(id).unwrap();
                    o.location = atlas_core::glam::Vec3::new(3.0, 0.0, 0.0);
                    o.material.base_color = [0.9, 0.3, 0.1, 1.0];
                    o.modifiers.push(atlas_core::modifiers::Modifier { kind: atlas_core::modifiers::ModKind::Subdivision { levels: 2 }, enabled: true });
                    app.ui_state.props_tab = crate::app::PropsTab::Modifiers;
                }
                "anim" => {
                    app.select_all();
                    app.set_frame(1.0);
                    app.insert_key();
                    app.set_frame(40.0);
                    app.insert_key();
                    app.set_frame(20.0);
                }
                "rig" => {
                    app.scene.cursor = atlas_core::glam::Vec3::new(3.5, 0.0, 0.0);
                    app.add_armature();
                    let aid = app.active().unwrap();
                    app.toggle_edit();
                    app.extrude_bone();
                    app.set_object_mode();
                    app.toggle_pose();
                    if let Some(a) = app.scene.get_mut(aid).and_then(|o| o.armature_mut()) {
                        a.bones[1].rot = atlas_core::glam::Vec3::new(0.0, 35.0, 0.0);
                    }
                    app.pose_sel = [1].into_iter().collect();
                    app.active_bone = Some(1);
                    app.add_ik();
                    app.ui_state.props_tab = crate::app::PropsTab::Data;
                    app.scene.cursor = atlas_core::glam::Vec3::ZERO;
                    app.frame_all();
                }
                "shape" => {
                    let id = app.active().unwrap();
                    app.add_shape_key();
                    if let Some(m) = app.scene.get_mut(id).and_then(|o| o.mesh_mut()) {
                        for v in m.verts.iter_mut() {
                            if v.z > 0.0 {
                                v.z += 1.0;
                            }
                        }
                    }
                    app.add_shape_key();
                    if let Some(o) = app.scene.get_mut(id) {
                        if let Some(k) = o.shape_keys.keys.first_mut() {
                            k.value = 0.5;
                        }
                    }
                    app.ui_state.props_tab = crate::app::PropsTab::Data;
                    app.frame_selected();
                }
                "palette" => app.ui_state.palette = Some("ext".into()),
                "add" => app.ui_state.add_menu_at = Some(egui::pos2(500.0, 300.0)),
                "render" => app.start_render(false),
                "touch" => app.prefs.touch = true,
                _ => {}
            }
        }
        crate::theme::apply(ctx, &app.prefs);
    }
    if frame == 10 && setup.contains("rigops") {
        // Exercise the whole rig pipeline through the real app methods.
        let names: Vec<String> = app.scene.objects.iter().map(|o| o.name.clone()).collect();
        eprintln!("RIGOPS objects: {names:?}");
        app.scene.cursor = atlas_core::glam::Vec3::ZERO;
        app.add_armature();
        let aid = app.active().unwrap();
        app.toggle_edit();
        app.extrude_bone();
        app.extrude_bone();
        let nb = app.scene.get(aid).and_then(|o| o.armature()).map(|a| a.bones.len()).unwrap();
        eprintln!("RIGOPS bones after 2x extrude: {nb} (expect 3)");
        app.set_object_mode();
        app.toggle_pose();
        app.pose_sel = [2].into_iter().collect();
        app.active_bone = Some(2);
        app.insert_bone_key();
        app.set_frame(10.0);
        if let Some(a) = app.scene.get_mut(aid).and_then(|o| o.armature_mut()) {
            a.bones[2].rot = atlas_core::glam::Vec3::new(0.0, 45.0, 0.0);
        }
        app.insert_bone_key();
        app.set_frame(1.0);
        let r = app.scene.get(aid).and_then(|o| o.armature()).map(|a| a.bones[2].rot.y).unwrap();
        eprintln!("RIGOPS bone key at frame 1: rot.y = {r:.1} (expect 0.0)");
        // Skin the startup cube to the armature and evaluate it posed.
        let cube = app.scene.objects.iter().find(|o| o.mesh().is_some()).map(|o| o.id).unwrap();
        app.parent_mesh_to_armature(cube, aid);
        app.set_frame(10.0);
        let skinned = app.scene.evaluated(cube, 10.0).unwrap();
        let base = app.scene.get(cube).unwrap().mesh().unwrap().verts.clone();
        let moved: usize = skinned.verts.iter().zip(&base).filter(|(s, b)| s.distance(**b) > 0.01).count();
        eprintln!("RIGOPS skinned verts moved at frame 10: {moved} of {} (expect > 0)", base.len());
        // IK: the tip must reach toward its target.
        app.add_ik();
        if let Some(a) = app.scene.get_mut(aid).and_then(|o| o.armature_mut()) {
            if let Some(c) = a.ik.first_mut() {
                c.target = atlas_core::glam::Vec3::new(1.5, 0.0, 1.5);
            }
        }
        let ends = app.scene.get(aid).and_then(|o| o.armature()).map(|a| a.solved_endpoints()).unwrap();
        eprintln!("RIGOPS IK tip distance to target: {:.3} (expect < 0.1)", ends[2].1.distance(atlas_core::glam::Vec3::new(1.5, 0.0, 1.5)));
        // Shape keys: capture a sculpt and mix it at half strength.
        app.set_object_mode();
        app.select_only(cube);
        app.add_shape_key();
        if let Some(m) = app.scene.get_mut(cube).and_then(|o| o.mesh_mut()) {
            for v in m.verts.iter_mut() {
                v.z += 2.0;
            }
        }
        app.add_shape_key();
        if let Some(o) = app.scene.get_mut(cube) {
            o.shape_keys.keys[0].value = 0.0;
        }
        let v0 = app.scene.evaluated(cube, 10.0).unwrap().verts[0];
        if let Some(o) = app.scene.get_mut(cube) {
            o.shape_keys.keys[0].value = 0.5;
        }
        let v5 = app.scene.evaluated(cube, 10.0).unwrap().verts[0];
        eprintln!("RIGOPS shape 0->0.5 moves vert 0 by {:.2} (expect ~1.0)", v5.distance(v0));
        app.commit();
    }
    if frame == 10 && setup.contains("ops") {
        // Drive real operations and report the results on stderr.
        let id = app.active().unwrap();
        let eye = app.last_eye.unwrap();
        let start = eye.project(atlas_core::glam::Vec3::ZERO).unwrap();
        app.begin_xform(crate::viewport::XKind::Move, Some(0), start, false);
        app.xform.as_mut().unwrap().mouse = start + atlas_core::glam::Vec2::new(120.0, 0.0);
        app.debug_update_xform();
        app.debug_confirm_xform();
        app.commit();
        let x = app.scene.get(id).unwrap().location;
        eprintln!("SELFTEST move along X: location = {x:?} (y,z must stay 0)");
        app.undo();
        eprintln!("SELFTEST undo: location = {:?}", app.scene.get(id).unwrap().location);
        app.toggle_edit();
        app.face_mode = true;
        app.edit_sel = [4, 5, 6, 7].into_iter().collect();
        app.extrude(ctx);
        app.xform = None;
        app.commit();
        let m = app.scene.get(id).unwrap().mesh().unwrap();
        eprintln!("SELFTEST extrude top face: {} verts, {} faces (expect 12, 10)", m.verts.len(), m.faces.len());
        app.edit_op("Inset Faces", |m, sel| *sel = m.inset(sel, 0.25));
        app.commit();
        let m = app.scene.get(id).unwrap().mesh().unwrap();
        eprintln!("SELFTEST inset: {} verts, {} faces (expect 16, 14)", m.verts.len(), m.faces.len());
        app.undo();
        app.undo();
        let m = app.scene.get(id).unwrap().mesh().unwrap();
        eprintln!("SELFTEST undo x2: {} verts, {} faces (expect 8, 6)", m.verts.len(), m.faces.len());
    }
    if frame == 30 {
        let p = path.clone();
        ctx.request_screenshot(move |img| {
            let [w, h] = img.size;
            let px: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
            let _ = image::save_buffer(&p, &px, w as u32, h as u32, image::ExtendedColorType::Rgba8);
        });
    }
    if frame == 40 {
        app.saved_marker();
        app.ui_state.allow_close = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}
