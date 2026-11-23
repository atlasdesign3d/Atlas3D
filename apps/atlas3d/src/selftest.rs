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
                "curve" => {
                    app.add_curve(atlas_core::curve::CurvePreset::Bezier);
                    let id = app.active().unwrap();
                    let o = app.scene.get_mut(id).unwrap();
                    o.location = atlas_core::glam::Vec3::new(-2.5, 0.0, 1.0);
                    o.material.base_color = [0.2, 0.6, 1.0, 1.0];
                    app.add_curve(atlas_core::curve::CurvePreset::Circle);
                    let id = app.active().unwrap();
                    app.scene.get_mut(id).unwrap().location = atlas_core::glam::Vec3::new(2.5, 0.0, 1.0);
                    app.ui_state.props_tab = crate::app::PropsTab::Data;
                }
                "curveedit" => {
                    app.add_curve(atlas_core::curve::CurvePreset::Bezier);
                    let id = app.active().unwrap();
                    let o = app.scene.get_mut(id).unwrap();
                    o.location = atlas_core::glam::Vec3::new(0.0, 0.0, 2.5);
                    o.material.base_color = [0.2, 0.6, 1.0, 1.0];
                    app.toggle_edit();
                    app.edit_sel = [1, 2].into_iter().collect();
                    app.ui_state.props_tab = crate::app::PropsTab::Data;
                }
                "text" => {
                    app.add_text();
                    let id = app.active().unwrap();
                    let o = app.scene.get_mut(id).unwrap();
                    if let atlas_core::scene::ObjKind::Text(t) = &mut o.kind {
                        t.text = "Atlas 3D".into();
                    }
                    o.material.base_color = [1.0, 0.8, 0.2, 1.0];
                    app.ui_state.props_tab = crate::app::PropsTab::Data;
                }
                "render" => app.start_render(false),
                "touch" => app.prefs.touch = true,
                _ => {}
            }
        }
        crate::theme::apply(ctx, &app.prefs);
    }
    if frame == 10 && setup.split(',').any(|p| p == "curvecheck") {
        // Drive the real curve/text operations and report on stderr.
        app.add_curve(atlas_core::curve::CurvePreset::Bezier);
        app.commit();
        let id = app.active().unwrap();
        let n0 = app.scene.get(id).unwrap().evaluated_mesh(1.0).unwrap().faces.len();
        app.curve_add_point();
        app.commit();
        let n1 = app.scene.get(id).unwrap().evaluated_mesh(1.0).unwrap().faces.len();
        eprintln!("SELFTEST curve add point: {n0} -> {n1} faces (must grow)");
        app.curve_remove_point();
        app.commit();
        app.toggle_edit();
        app.edit_sel = [0].into_iter().collect();
        app.delete();
        app.commit();
        let pts = match &app.scene.get(id).unwrap().kind {
            atlas_core::scene::ObjKind::Curve(c) => c.points.len(),
            _ => 0,
        };
        eprintln!("SELFTEST curve delete point in edit mode: {pts} points (expect 3)");
        app.toggle_edit();
        app.convert_to_mesh();
        app.commit();
        let mesh = app.scene.get(id).unwrap().mesh().is_some();
        eprintln!("SELFTEST convert curve to mesh: is_mesh={mesh} (expect true)");
        app.undo();
        let curve = matches!(&app.scene.get(id).unwrap().kind, atlas_core::scene::ObjKind::Curve(_));
        eprintln!("SELFTEST undo convert: is_curve={curve} (expect true)");
        app.add_text();
        app.commit();
        let tid = app.active().unwrap();
        if let atlas_core::scene::ObjKind::Text(t) = &mut app.scene.get_mut(tid).unwrap().kind {
            t.text = "Ag".into();
        }
        let tf = app.scene.get(tid).unwrap().evaluated_mesh(1.0).unwrap().faces.len();
        app.convert_to_mesh();
        app.commit();
        let tm = app.scene.get(tid).unwrap().mesh().unwrap().faces.len();
        eprintln!("SELFTEST text convert: {tf} -> {tm} faces (must match)");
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
