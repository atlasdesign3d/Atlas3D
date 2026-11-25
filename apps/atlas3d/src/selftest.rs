//! Developer self-check: `ATLAS_SHOT=out.png ATLAS_SETUP=edit cargo run`
//! sets up a state, saves a screenshot of the window and quits. Used to
//! verify the interface without clicking by hand.

use crate::app::App;
use eframe::egui;

/// `ATLAS_SIZE=900x412` pretends the screen is that big (a landscape phone),
/// whatever the window manager does with the real window.
pub fn forced_screen() -> Option<egui::Vec2> {
    std::env::var("ATLAS_SHOT").ok()?;
    let v = std::env::var("ATLAS_SIZE").ok()?;
    let (w, h) = v.split_once('x')?;
    Some(egui::vec2(w.parse().ok()?, h.parse().ok()?))
}

// ---------------------------------------------------------------------
// `ATLAS_SETUP=pietest`: synthetic key and pointer events drive the pie menus,
// the Tab tap/hold, a rebound shortcut and the favorites key. Results go to
// stderr as `SELFTEST ...` lines.

#[derive(Clone, Copy)]
enum Ev {
    /// Pointer to the view center plus an offset.
    Move(f32, f32),
    Key(egui::Key, bool, egui::Modifiers),
    Click(bool),
}

fn script() -> Vec<(f64, Ev)> {
    use egui::{Key, Modifiers as M};
    vec![
        (0.0, Ev::Move(0.0, 0.0)),
        // Hold Z, flick west, release: Wireframe.
        (0.2, Ev::Key(Key::Z, true, M::NONE)),
        (0.7, Ev::Move(-150.0, 0.0)),
        (1.0, Ev::Key(Key::Z, false, M::NONE)),
        // Tab tap twice: Edit Mode, then back.
        (1.6, Ev::Key(Key::Tab, true, M::NONE)),
        (1.7, Ev::Key(Key::Tab, false, M::NONE)),
        (2.1, Ev::Key(Key::Tab, true, M::NONE)),
        (2.2, Ev::Key(Key::Tab, false, M::NONE)),
        // Tab hold: Mode pie, flick west (Edit Mode), release.
        (2.6, Ev::Move(0.0, 0.0)),
        (2.7, Ev::Key(Key::Tab, true, M::NONE)),
        (3.3, Ev::Move(-150.0, 0.0)),
        (3.5, Ev::Key(Key::Tab, false, M::NONE)),
        // Quick tap on Z leaves the pie open; click the east slot (Solid).
        (4.4, Ev::Move(0.0, 0.0)),
        (4.5, Ev::Key(Key::Z, true, M::NONE)),
        (4.55, Ev::Key(Key::Z, false, M::NONE)),
        (5.1, Ev::Move(150.0, 0.0)),
        (5.2, Ev::Click(true)),
        (5.25, Ev::Click(false)),
        // Rebound shortcut: Duplicate is now Shift+C.
        (5.9, Ev::Move(0.0, 100.0)),
        (6.0, Ev::Key(Key::C, true, M::SHIFT)),
        (6.05, Ev::Key(Key::C, false, M::SHIFT)),
        // Q opens the favorites.
        (6.6, Ev::Key(Key::Q, true, M::NONE)),
        (6.65, Ev::Key(Key::Q, false, M::NONE)),
    ]
}

thread_local! {
    static T0: std::cell::Cell<Option<f64>> = const { std::cell::Cell::new(None) };
    static LAST: std::cell::Cell<f64> = const { std::cell::Cell::new(-1.0) };
    static POS: std::cell::Cell<Option<egui::Pos2>> = const { std::cell::Cell::new(None) };
    static CHECK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Called before every frame (see `App::raw_input_hook`).
pub fn inject(app: &mut App, raw: &mut egui::RawInput) {
    if std::env::var("ATLAS_SHOT").is_err() || !std::env::var("ATLAS_SETUP").unwrap_or_default().contains("pietest") || app.frames_seen() < 8 {
        return;
    }
    let now = raw.time.unwrap_or(0.0);
    let t0 = T0.with(|t| match t.get() {
        Some(v) => v,
        None => {
            t.set(Some(now));
            now
        }
    });
    let (prev, t) = (LAST.with(|l| l.replace(now - t0)), now - t0);
    let Some(view) = app.ui_state.ux.viewport else { return };
    let c = view.center();
    for (at, ev) in script() {
        if at <= prev || at > t {
            continue;
        }
        match ev {
            Ev::Move(dx, dy) => {
                let p = c + egui::vec2(dx, dy);
                POS.with(|q| q.set(Some(p)));
                raw.events.push(egui::Event::PointerMoved(p));
            }
            Ev::Key(key, pressed, modifiers) => {
                raw.events.push(egui::Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers });
            }
            Ev::Click(pressed) => {
                let p = POS.with(|q| q.get()).unwrap_or(c);
                raw.events.push(egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
            }
        }
    }
}

/// Results of the script, printed as time passes. Returns true when done.
fn check(app: &mut App) -> bool {
    use crate::actions::Act;
    let Some(t0) = T0.with(|t| t.get()) else { return false };
    let t = app.time - t0;
    let checks: [(f64, &str); 8] = [
        (1.4, "flick west in the shading pie picks Wireframe"),
        (2.0, "tap Tab enters Edit Mode"),
        (2.4, "tap Tab again leaves it"),
        (3.2, "holding Tab opens the Mode pie"),
        (3.8, "flick west in the Mode pie picks Edit Mode"),
        (5.0, "quick tap on Z keeps the pie open"),
        (5.6, "clicking the east slot picks Solid"),
        (6.4, "Shift+C runs the rebound Duplicate"),
    ];
    let i = CHECK.with(|c| c.get());
    if i < checks.len() && t >= checks[i].0 {
        CHECK.with(|c| c.set(i + 1));
        let (_, what) = checks[i];
        let ok = match i {
            0 => app.shading == crate::render::Shading::Wireframe && !app.ui_state.ux.has_pie(),
            1 => app.mode == crate::app::Mode::Edit,
            2 => app.mode == crate::app::Mode::Object,
            3 => app.ui_state.ux.has_pie(),
            4 => app.mode == crate::app::Mode::Edit && !app.ui_state.ux.has_pie(),
            5 => app.ui_state.ux.has_pie(),
            6 => app.shading == crate::render::Shading::Solid && !app.ui_state.ux.has_pie(),
            _ => app.scene.objects.len() == 4,
        };
        eprintln!("SELFTEST {what}: {}", if ok { "ok" } else { "FAILED" });
        if i == 4 {
            app.set_object_mode();
            app.prefs.keymap.set("Duplicate", &atlas_core::ux::Combo::new(false, true, false, "C"));
            crate::actions::set_keymap(&app.prefs.keymap);
            app.selection = vec![app.scene.objects[0].id];
            app.shading = crate::render::Shading::Material;
        }
    }
    if t >= 6.9 {
        let ok = app.ui_state.ux.favorites_at.is_some();
        eprintln!("SELFTEST Q opens the favorites: {}", if ok { "ok" } else { "FAILED" });
        let _ = Act::Favorites;
        return true;
    }
    false
}

pub fn step(app: &mut App, ctx: &egui::Context, frame: u64) {
    let Ok(path) = std::env::var("ATLAS_SHOT") else { return };
    let setup = std::env::var("ATLAS_SETUP").unwrap_or_default();
    ctx.request_repaint();
    if setup.contains("pietest") && frame > 8 {
        if check(app) {
            app.saved_marker();
            app.ui_state.allow_close = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        return;
    }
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
                "overlays" => {
                    app.prefs.overlays.stats = true;
                    app.prefs.overlays.wire_on_top = true;
                    app.prefs.overlays.matcap = 2;
                }
                "faceori" => app.prefs.overlays.face_orientation = true,
                "measure" => {
                    use atlas_core::glam::Vec3;
                    app.ui_state.ux.tool = crate::ux::DrawTool::Ruler;
                    app.ui_state.ux.ruler = vec![Vec3::new(-1.0, -1.0, 1.0), Vec3::new(1.0, -1.0, 1.0), Vec3::new(1.0, 1.0, 1.0)];
                    app.scene.annotations.push((0..20).map(|i| Vec3::new(-2.0 + i as f32 * 0.2, 0.0, 2.0 + (i as f32 * 0.5).sin() * 0.3)).collect());
                }
                "pie" => crate::actions::Act::PieMain.run(app, ctx),
                "pieshade" => crate::actions::Act::PieShading.run(app, ctx),
                "pieview" => crate::actions::Act::PieView.run(app, ctx),
                "piemode" => crate::actions::Act::PieMode.run(app, ctx),
                "fav" => {
                    app.prefs.favorites = ["Duplicate", "Extrude", "FrameSelected", "ToggleXray", "InsertKey"].map(String::from).to_vec();
                    crate::actions::Act::Favorites.run(app, ctx);
                }
                "favempty" => crate::actions::Act::Favorites.run(app, ctx),
                "history" => {
                    for (i, l) in ["Move", "Rotate", "Scale", "Duplicate"].iter().enumerate() {
                        app.selection = vec![app.scene.objects[0].id];
                        app.scene.get_mut(app.selection[0]).unwrap().location.x += i as f32 + 1.0;
                        app.label(l);
                        app.commit();
                    }
                    app.undo();
                    app.ui_state.ux.history_open = true;
                }
                "prefs" | "prefsfav" | "prefskeys" => {
                    app.ui_state.prefs_open = true;
                    app.ui_state.ux.prefs_tab = if setup.contains("prefskeys") { 2 } else if setup.contains("prefsfav") { 1 } else { 0 };
                    app.prefs.favorites = ["Duplicate", "Extrude", "FrameSelected"].map(String::from).to_vec();
                    app.prefs.keymap.set("Duplicate", &atlas_core::ux::Combo::new(false, true, false, "C"));
                    crate::actions::set_keymap(&app.prefs.keymap);
                }
                "ws_model" => crate::ux::apply_workspace(app, atlas_core::ux::Workspace::Modeling),
                "ws_anim" => crate::ux::apply_workspace(app, atlas_core::ux::Workspace::Animation),
                "ws_render" => crate::ux::apply_workspace(app, atlas_core::ux::Workspace::Render),
                "pcf" => {
                    let p = std::env::var("ATLAS_PCF").unwrap_or("/tmp/test.pcf".to_string());
                    let p = std::path::PathBuf::from(p);
                    if p.exists() {
                        app.import_pcf(&p);
                        app.set_frame(48.0);
                        app.ui_state.props_tab = crate::app::PropsTab::Data;
                    }
                }
                "fx" => {
                    use atlas_core::particles::FxPreset;
                    app.add_effect(FxPreset::Fire);
                    let a = app.active().unwrap();
                    app.scene.get_mut(a).unwrap().location = atlas_core::glam::Vec3::new(-2.5, 0.0, 0.0);
                    app.add_effect(FxPreset::Snow);
                    let b = app.active().unwrap();
                    app.scene.get_mut(b).unwrap().location = atlas_core::glam::Vec3::new(2.5, 0.0, 0.0);
                    app.set_frame(30.0);
                    app.select_only(a);
                    app.ui_state.props_tab = crate::app::PropsTab::Data;
                }
                "phys" => {
                    use atlas_core::physics::BodyKind;
                    use atlas_core::primitives::Primitive;
                    app.add_primitive(Primitive::UvSphere);
                    let ball = app.active().unwrap();
                    let o = app.scene.get_mut(ball).unwrap();
                    o.location = atlas_core::glam::Vec3::new(-2.0, 0.0, 5.0);
                    o.physics = BodyKind::Active;
                    o.bounciness = 0.7;
                    app.add_primitive(Primitive::Cube);
                    let bx = app.active().unwrap();
                    let o = app.scene.get_mut(bx).unwrap();
                    o.location = atlas_core::glam::Vec3::new(2.0, 0.0, 6.0);
                    o.rotation = atlas_core::glam::Vec3::new(20.0, 0.0, 30.0);
                    o.physics = BodyKind::Active;
                    app.add_primitive(Primitive::Plane);
                    let fl = app.active().unwrap();
                    let o = app.scene.get_mut(fl).unwrap();
                    o.scale = atlas_core::glam::Vec3::new(5.0, 5.0, 1.0);
                    o.physics = BodyKind::Passive;
                    app.bake_physics();
                    app.set_frame(80.0);
                    app.select_only(bx);
                }
                "uv" => {
                    app.uv_open = true;
                    // Spread the islands so the screenshot shows more than one.
                    let id = app.active().unwrap();
                    if let Some(m) = app.scene.get_mut(id).and_then(|o| o.mesh_mut()) {
                        m.unwrap_smart(None);
                    }
                    app.uv_sel = [(0, 0), (0, 1), (0, 2), (0, 3)].into_iter().collect();
                }
                "sculpt" => app.toggle_sculpt(),
                "tex" => {
                    // Procedural checker texture on the active object.
                    let id = app.active().unwrap();
                    let (w, h) = (128u32, 128u32);
                    let mut rgba = vec![0u8; (w * h * 4) as usize];
                    for y in 0..h {
                        for x in 0..w {
                            let c = if (x / 16 + y / 16) % 2 == 0 { 230u8 } else { 40u8 };
                            let o = ((y * w + x) * 4) as usize;
                            rgba[o..o + 4].copy_from_slice(&[c, (c as u16 * 180 / 230) as u8, 60, 255]);
                        }
                    }
                    let mut png = Vec::new();
                    {
                        use image::ImageEncoder;
                        image::codecs::png::PngEncoder::new(&mut png).write_image(&rgba, w, h, image::ExtendedColorType::Rgba8).unwrap();
                    }
                    let o = app.scene.get_mut(id).unwrap();
                    o.material.base_tex = atlas_core::texture::TextureSlot::from_path("selftest-checker.png");
                    o.material.base_tex.embed_force(&png, "image/png");
                    app.shading = crate::render::Shading::Material;
                }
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
    if frame == 10 && setup.contains("opsuv") {
        // Drive the UV/sculpt/texture operations headlessly and report on stderr.
        let id = app.active().unwrap();
        if let Some(m) = app.scene.get_mut(id).and_then(|o| o.mesh_mut()) {
            m.unwrap_smart(None);
        }
        let m = app.scene.get(id).unwrap().mesh().unwrap();
        eprintln!("SELFTEST smart unwrap: has_uvs={} corners={}", m.has_uvs(), m.uvs.iter().map(|u| u.len()).sum::<usize>());
        let before = m.verts[7].z;
        if let Some(m) = app.scene.get_mut(id).and_then(|o| o.mesh_mut()) {
            m.sculpt_dab(
                atlas_core::sculpt::Brush::Draw,
                &atlas_core::sculpt::Dab {
                    center: atlas_core::glam::Vec3::new(0.0, 0.0, 1.0),
                    normal: atlas_core::glam::Vec3::Z,
                    radius: 2.0,
                    strength: 0.5,
                    delta: atlas_core::glam::Vec3::ZERO,
                    invert: false,
                },
                false,
            );
        }
        let m = app.scene.get(id).unwrap().mesh().unwrap();
        eprintln!("SELFTEST sculpt draw: top vert z {before} -> {} (must grow)", m.verts[7].z);
        if let Some(m) = app.scene.get_mut(id).and_then(|o| o.mesh_mut()) {
            m.ensure_mask();
            m.sculpt_mask[7] = 1.0;
        }
        app.commit();
        let j = app.scene.to_json();
        let back = atlas_core::scene::Scene::from_json(&j).unwrap();
        eprintln!("SELFTEST save/load: {} objects, roundtrip_eq={} json_bytes={}", back.objects.len(), back == app.scene, j.len());
        let img = app.tex_cache.get(&app.scene.get(id).unwrap().material.base_tex, None);
        eprintln!("SELFTEST texture resolve: {} (tex setup embeds a checker)", if img.is_some() { "ok" } else { "none" });
    }
    if frame == 30 {
        let p = path.clone();
        let crop = forced_screen().map(|v| egui::Rect::from_min_size(egui::Pos2::ZERO, v));
        let ppp = ctx.pixels_per_point();
        ctx.request_screenshot(move |img| {
            let img = match crop {
                Some(r) => std::sync::Arc::new(img.region(&r, Some(ppp))),
                None => img,
            };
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
