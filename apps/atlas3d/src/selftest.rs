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
                "palette" => app.ui_state.palette = Some("ext".into()),
                "add" => app.ui_state.add_menu_at = Some(egui::pos2(500.0, 300.0)),
                "render" => app.start_render(false),
                "media" => {
                    // A timeline sound plus a video plane, from generated files.
                    let dir = std::env::temp_dir().join("atlas3d-selftest-media");
                    let _ = std::fs::create_dir_all(&dir);
                    let wav = dir.join("tone.wav");
                    let _ = crate::media::write_test_wav(&wav, 3.0, 440.0);
                    app.scene.sounds.push(atlas_core::audio::AudioClip::new(wav.display().to_string(), 10));
                    let seq = dir.join("seq");
                    let _ = std::fs::create_dir_all(&seq);
                    for (i, c) in [[255u8, 70, 70, 255], [70, 255, 70, 255], [70, 70, 255, 255], [255, 255, 70, 255]].into_iter().enumerate() {
                        let img = image::RgbaImage::from_pixel(64, 64, image::Rgba(c));
                        let _ = img.save(seq.join(format!("f_{i:05}.png")));
                    }
                    let mut o = atlas_core::scene::Object::new(
                        0,
                        "Video",
                        atlas_core::scene::ObjKind::Mesh(atlas_core::mesh::MeshRef::new(atlas_core::primitives::plane(2.0))),
                    );
                    o.location = atlas_core::glam::Vec3::new(3.0, 0.0, 1.0);
                    o.video = Some(atlas_core::video::VideoSource {
                        path: seq.display().to_string(),
                        kind: atlas_core::video::VideoKind::Sequence,
                        fps: 24,
                        start_frame: 1,
                        prefix: "f_".into(),
                        ext: ".png".into(),
                    });
                    let id = app.scene.add(o);
                    app.selection = vec![id];
                    app.ui_state.sounds_open = true;
                }
                "touch" => app.prefs.touch = true,
                _ => {}
            }
        }
        crate::theme::apply(ctx, &app.prefs);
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
