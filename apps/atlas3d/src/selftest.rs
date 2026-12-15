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

/// `ATLAS_SETUP=outliner3000`: from frame 10 on, print how long the Scene list
/// took to draw (`ATLAS_OUTLINER_FULL=1` draws every row, like before the
/// list was virtualised, for comparison).
fn outliner_timing(frame: u64) {
    if (10..40).contains(&frame) {
        let (us, rows) = crate::ui_outliner::last_draw();
        eprintln!("SELFTEST outliner frame={frame} rows_drawn={rows} list_draw_us={us}");
    }
}

pub fn step(app: &mut App, ctx: &egui::Context, frame: u64) {
    // Frame-time bench (`ATLAS_BENCH`) runs without a screenshot: it owns
    // the run and quits by itself, so it goes before the `ATLAS_SHOT` gate.
    if crate::ui_look::bench_step(app, ctx, frame) {
        return;
    }
    let bench = std::env::var_os("ATLAS_BENCH").is_some();
    let shot = std::env::var("ATLAS_SHOT").ok();
    if shot.is_none() && !bench {
        return;
    }
    let setup = std::env::var("ATLAS_SETUP").unwrap_or_default();
    ctx.request_repaint();
    if setup.contains("formatedges") {
        ctx.request_repaint();
        if crate::selftest_format::step(app, ctx, frame) {
            return;
        }
    }
    if setup.contains("outliner3000") {
        outliner_timing(frame);
    }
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
            app.prefs.lang = atlas_core::i18n::Lang::from_code(&l).unwrap_or_default();
            atlas_core::i18n::set_lang(app.prefs.lang);
        }
        if let Some(z) = std::env::var("ATLAS_ZOOM").ok().and_then(|z| z.parse::<f32>().ok()) {
            ctx.set_zoom_factor(z); // small tiled windows: zoom out to see the whole layout
        }
        if !setup.contains("welcome") {
            app.ui_state.welcome = false;
        }
        for part in setup.split(',') {
            match part {
                "unity-import" | "unity-home" => {
                    let source = std::env::var("ATLAS_UNITY_FIXTURE").expect("synthetic Unity fixture path");
                    let before = atlas_core::projects::list_projects(&crate::platform::projects_dir());
                    app.import_unity(std::path::Path::new(&source));
                    let project = atlas_core::projects::list_projects(&crate::platform::projects_dir()).into_iter()
                        .find(|p| !before.iter().any(|old| old.dir == p.dir)).expect("new Unity copy");
                    let (json, _) = atlas_core::projects::load_project_scene(&project.dir).unwrap();
                    let scene = atlas_core::scene::Scene::from_json(&json).unwrap();
                    assert!(scene.objects.iter().any(|o| o.mesh().is_some()));
                    assert!(project.dir.join("unity-import-report.txt").is_file());
                    app.saved_marker();
                    app.open_project(&project.name);
                    app.ui_state.home_open = part == "unity-home";
                    eprintln!("SELFTEST Unity import: new copy, portable save/reopen, {} objects, report present: {}", scene.objects.len(), project.dir.display());
                }
                "batchbackup" | "batchbackup-done" | "batchrestore" | "batchrestore-done" => {
                    let root = crate::platform::projects_dir();
                    for n in ["Casa", "Coche rojo", "Personaje", "Escena larga"] {
                        let name = atlas_core::projects::unique_project_name(&root, n);
                        app.open_project(&name);
                        app.save(false);
                    }
                    app.saved_marker();
                    app.ui_state.welcome = false;
                    app.ui_state.home_open = false;
                    crate::ui_batch_backup::open(app);
                    if part == "batchbackup-done" {
                        app.batch_backup_selftest_run();
                    }
                    if part.starts_with("batchrestore") {
                        app.batch_restore_selftest(part == "batchrestore-done");
                    }
                    eprintln!("SELFTEST batch backup window ready ({part})");
                }
                "store-sketchfab" | "store-sfmlab" => {
                    let site = if part == "store-sketchfab" { crate::ui_store::Site::Sketchfab } else { crate::ui_store::Site::Sfmlab };
                    app.store.open_site(site, "");
                    if std::env::var_os("ATLAS_STORE_SAMPLE").is_some() {
                        app.store.selftest_fill();
                    }
                    eprintln!("SELFTEST store window open ({part})");
                }
                "projects" | "versions" | "library" | "downloads" => {
                    let root = crate::platform::projects_dir();
                    let name = atlas_core::projects::unique_project_name(&root, "Proyecto de prueba");
                    app.open_project(&name);
                    app.keep_version_now();
                    let version = atlas_core::projects::list_versions(&app.project_dir().unwrap())[0].path.clone();
                    let before = app.scene.clone();
                    app.scene.objects[0].location.x += 5.0;
                    app.label("Move");
                    app.commit();
                    let changed = app.scene.clone();
                    app.restore_version_file(&version, "test");
                    assert_eq!(app.scene, before);
                    app.undo();
                    assert_eq!(app.scene, changed);
                    app.redo();
                    assert_eq!(app.scene, before);
                    let id = app.scene.objects[0].id;
                    app.save_object_to_library(id, "Cubo de prueba");
                    let item = atlas_core::projects::list_library_items(&crate::platform::library_dir()).pop().unwrap();
                    app.add_from_library(&item.dir);
                    assert_eq!(app.scene.objects.len(), before.objects.len() + 1);
                    let backup = root.parent().unwrap().join("backup.zip");
                    app.export_backup(&backup);
                    assert!(backup.exists());
                    app.saved_marker();
                    app.import_backup(&backup);
                    assert_ne!(app.project_name().unwrap(), name);
                    app.save_project_thumbnail();
                    app.ui_state.home_open = part == "projects";
                    app.ui_state.versions_open = part == "versions";
                    app.ui_state.library_open = part == "library";
                    app.ui_state.downloads_open = part == "downloads";
                    eprintln!("SELFTEST projects: restore/undo/redo, library reuse, ZIP export/import passed");
                }
                "nla" => {
                    let id = app.active().unwrap();
                    let object = app.scene.get_mut(id).unwrap();
                    object.location.x = 0.;
                    object.key_props(&["location.0"], 1., atlas_core::anim::Interp::Linear);
                    object.location.x = 4.;
                    object.key_props(&["location.0"], 25., atlas_core::anim::Interp::Linear);
                    app.scene.save_action(id);
                    app.scene.add_strip(id, 0, 1.);
                    app.scene.get_mut(id).unwrap().strips[0].repeat = 3;
                    app.scene.get_mut(id).unwrap().strips[0].blend_in = 6.;
                    app.scene.add_strip(id, 0, 30.);
                    app.set_frame(13.);
                    let eye = app.view.eye(atlas_core::glam::Vec2::ZERO, atlas_core::glam::Vec2::splat(400.));
                    assert!(!app.build_desc(&eye, true).items.is_empty());
                    app.ui_state.props_tab = crate::app::PropsTab::Object;
                    eprintln!("SELFTEST NLA: action saved, strip repeated, scrubbed to frame 13");
                }
                "handoff" => {
                    use atlas_core::physics::{BodyKind, Handoff};
                    use atlas_core::primitives::Primitive;
                    app.add_primitive(Primitive::UvSphere);
                    let ball = app.active().unwrap();
                    let o = app.scene.get_mut(ball).unwrap();
                    o.location = atlas_core::glam::Vec3::new(-3.0, 0.0, 4.0);
                    o.key_props(&atlas_core::scene::KEY_LOC, 1., atlas_core::anim::Interp::Linear);
                    o.location.x = 3.0;
                    o.key_props(&atlas_core::scene::KEY_LOC, 20., atlas_core::anim::Interp::Linear);
                    atlas_core::quick_anim::PhysicsPreset::BouncyBall.apply(o);
                    o.handoff = Handoff { release: Some(10.), resume: None };
                    assert_eq!(o.physics, BodyKind::Active);
                    app.bake_physics();
                    app.set_frame(30.0);
                    app.ui_state.props_tab = crate::app::PropsTab::Object;
                    eprintln!("SELFTEST handoff: keys until 10, physics after");
                }
                "attachments" => {
                    let id = app.active().unwrap();
                    let target = app.scene.add(atlas_core::scene::Object::new(0,"Hand",atlas_core::scene::ObjKind::Empty));
                    app.scene.get_mut(id).unwrap().anchor_target = Some(target);
                    app.scene.anchor_event(id,Some(target),None,1.).unwrap();
                    app.scene.anchor_event(id,None,None,12.).unwrap();
                    app.scene.anchor_event(id,Some(target),None,20.).unwrap();
                    app.set_frame(8.);
                    app.ui_state.props_tab = crate::app::PropsTab::Object;
                    eprintln!("SELFTEST attachments: grip 1, release 12, regrip 20; visible at 8");
                }
                "autorig" | "retarget" => {
                    // A stand-in character (a wide slab), markers guessed from its size.
                    app.add_primitive(atlas_core::primitives::Primitive::Cube);
                    let id = app.active().unwrap();
                    let o = app.scene.get_mut(id).unwrap();
                    o.scale = atlas_core::glam::Vec3::new(0.9, 0.15, 0.875);
                    o.location = atlas_core::glam::Vec3::new(0.0, 0.0, 0.875);
                    app.auto_rig_start();
                    app.ui_state.props_tab = crate::app::PropsTab::Data;
                    if part == "retarget" {
                        app.auto_rig_generate();
                        let rig = app.active().unwrap();
                        app.add_human_rig();
                        let src = app.active().unwrap();
                        let mut p = atlas_core::quickchar::WalkParams::walk(1, 24, 24);
                        p.end = 24;
                        atlas_core::quickchar::generate_walk(app.scene.get_mut(src).unwrap(), &p);
                        app.rig_ui.auto.source = Some(src);
                        app.select_only(rig);
                        app.retarget_animation();
                        assert!(app.scene.get(rig).unwrap().action.curves.keys().any(|k| k.starts_with("bone.")));
                        app.select_only(rig);
                        eprintln!("SELFTEST autorig: rig generated, walk retargeted onto it");
                    }
                }
                "edit" => {
                    app.toggle_edit();
                    app.set_edit_sel_mode(crate::app::EditSelMode::Face);
                    app.edit_sel = [4, 5, 6, 7].into_iter().collect();
                }
                "edge" => {
                    if app.mode != crate::app::Mode::Edit { app.toggle_edit(); }
                    app.set_edit_sel_mode(crate::app::EditSelMode::Edge);
                }
                "modeling" => {
                    // Edit Mode with a vertex group, proportional editing and the Spin window.
                    app.toggle_edit();
                    app.edit_sel = [0, 1, 2, 3].into_iter().collect();
                    app.mt.group_name = "Arm".into();
                    app.group_new();
                    app.group_assign();
                    app.mt.prop_on = true;
                    app.mt.spin_open = true;
                    app.ui_state.props_tab = crate::app::PropsTab::Data;
                }
                "toon" => {
                    app.commit();
                    let before = app.scene.clone();
                    crate::actions::Act::AnimePreset.run(app,ctx);
                    app.commit();
                    let after = app.scene.clone();
                    assert_ne!(before,after);
                    app.undo();
                    assert_eq!(app.scene,before);
                    app.redo();
                    assert_eq!(app.scene,after);
                    assert_eq!(atlas_core::scene::Scene::from_json(&app.scene.to_json()).unwrap(),after);
                    eprintln!("SELFTEST toon preset undo/redo/save roundtrip passed");
                }
                "material-editor" => {
                    app.material_editor.open = true;
                    app.shading = crate::render::Shading::Material;
                    app.ui_state.props_tab = crate::app::PropsTab::Material;
                    if let Some(id) = app.active() {
                        let (_,rgba) = atlas_core::pattern::generate_pattern(atlas_core::pattern::PatternKind::Checks,4.,[0.08,0.16,0.3,1.],[0.9,0.65,0.2,1.],256,256);
                        app.scene.get_mut(id).unwrap().material.base_tex.embed_force(&atlas_core::pattern::encode_png_rgba(256,256,&rgba),"image/png");
                    }
                }
                "realistic" | "realistic-before" => crate::ui_surface::demo_scene(app, part == "realistic"),
                "material" => app.shading = crate::render::Shading::Material,
                "mat_tab" => {
                    app.shading = crate::render::Shading::Material;
                    app.ui_state.props_tab = crate::app::PropsTab::Material;
                    app.prefs.show_sidebar = true;
                    app.prefs.adaptive_side = 2;
                    app.ui_state.ux.panel_hint = Some(crate::ux::PanelHint::Properties);
                }
                "light" => {
                    app.prefs.dark = false;
                    crate::theme::apply(ctx, &app.prefs);
                }
                "export" => app.ui_state.export_for = Some("fbx"),
                "mods" => {
                    app.add_primitive(atlas_core::primitives::Primitive::Cube);
                    let id = app.active().unwrap();
                    let o = app.scene.get_mut(id).unwrap();
                    o.location = atlas_core::glam::Vec3::new(3.0, 0.0, 0.0);
                    o.material.base_color = [0.9, 0.3, 0.1, 1.0];
                    o.modifiers.push(atlas_core::modifiers::Modifier { kind: atlas_core::modifiers::ModKind::Subdivision { levels: 2, render_levels: None }, enabled: true });
                    app.ui_state.props_tab = crate::app::PropsTab::Modifiers;
                }
                "boolean" => {
                    use atlas_core::{csg::BooleanOp, modifiers::{Modifier, ModKind}};
                    let owner = app.active().unwrap();
                    app.add_primitive(atlas_core::primitives::Primitive::Cube);
                    let target = app.active().unwrap();
                    app.scene.get_mut(target).unwrap().location = atlas_core::glam::Vec3::new(0.7, 0.3, 0.5);
                    app.scene.get_mut(target).unwrap().visible = false;
                    let o = app.scene.get_mut(owner).unwrap();
                    o.modifiers.push(Modifier { enabled: true, kind: ModKind::Boolean { target: Some(target), op: BooleanOp::Difference } });
                    app.select_only(owner);
                    app.ui_state.props_tab = crate::app::PropsTab::Modifiers;
                }
                "deform" => {
                    // A lattice around a cube (with a taper), two fused metaballs and a Cast.
                    app.add_primitive(atlas_core::primitives::Primitive::Cube);
                    app.add_lattice();
                    let lid = app.active().unwrap();
                    if let Some(o) = app.scene.get_mut(lid) {
                        if let atlas_core::scene::ObjKind::Lattice(l) = &mut o.kind {
                            for i in 0..l.points.len() {
                                let r = l.rest_of(i);
                                let k = 1.0 - 0.6 * (r.z + 0.5);
                                l.points[i] = atlas_core::glam::Vec3::new(r.x * k, r.y * k, r.z);
                            }
                        }
                    }
                    app.add_metaball();
                    app.add_metaball();
                    let id = app.active().unwrap();
                    for (i, o) in app.scene.objects.iter_mut().filter(|o| matches!(o.kind, atlas_core::scene::ObjKind::Meta(_))).enumerate() {
                        o.location = atlas_core::glam::Vec3::new(4.0 + i as f32 * 1.2, 0.0, 0.0);
                    }
                    let _ = id;
                    app.select_only(lid);
                    app.ui_state.props_tab = crate::app::PropsTab::Data;
                }
                "modtab" => {
                    if let Some(o) = app.scene.objects.first_mut() {
                        o.visible = false;
                    }
                    if let Some(id) = app.scene.objects.iter().rev().find(|o| !o.modifiers.is_empty()).map(|o| o.id) {
                        app.select_only(id);
                        app.ui_state.props_tab = crate::app::PropsTab::Modifiers;
                    }
                }
                "anim" => {
                    app.select_all();
                    app.set_frame(1.0);
                    app.insert_key();
                    app.set_frame(40.0);
                    app.insert_key();
                    app.set_frame(20.0);
                }
                "secondary" => {
                    use atlas_core::{glam::Vec3,mesh::MeshRef,scene::{Object,ObjKind},secondary::{Cloth,Spring}};
                    app.scene.objects.clear();
                    app.scene.frame_end=24;
                    let mut m=atlas_core::primitives::grid(8,2.0);
                    for v in &mut m.verts { *v=Vec3::new(v.x,0.0,v.y+3.0); }
                    let pins=m.verts.iter().enumerate().filter(|(_,v)|v.z>3.99).map(|(i,_)|i).collect();
                    let mut cloth=Object::new(0,"Cloth · pinned top",ObjKind::Mesh(MeshRef::new(m)));
                    cloth.sim.cloth=Some(Cloth{pins,..Default::default()});app.scene.add(cloth);
                    let mut a=atlas_core::rig::Armature::new();a.bones[0].tail=Vec3::X;a.extrude(0);
                    for b in &mut a.bones {b.spring=Some(Spring::default());}
                    let mut rig=Object::new(0,"Spring chain",ObjKind::Armature(a));rig.location=Vec3::new(2.0,0.0,3.0);
                    let id=app.scene.add(rig);app.select_only(id);app.active_bone=Some(0);
                    app.ui_state.props_tab=crate::app::PropsTab::Data;
                    app.set_frame(18.0);app.frame_all();
                }
                "human" => {
                    app.add_human_rig();
                    app.rig_ui.quick.hands[0].fist = 0.8;
                    let id = app.active().unwrap();
                    app.rig_ui.quick.hand_side = 0;
                    app.generate_walk();
                    app.scene.get_mut(id).unwrap().quick.sliders.push(atlas_core::quickchar::PoseSlider { name: "Bow".into(), bones: Default::default(), shapes: Default::default(), value: 0.0 });
                    app.ui_state.props_tab = crate::app::PropsTab::Data;
                    app.set_frame(10.0);
                    app.frame_all();
                }
                "pencil" | "pencil-render" => {
                    use atlas_core::glam::Vec3;
                    use atlas_core::pencil::{PencilPoint, Stroke};
                    let cubes: Vec<_> = app.scene.objects.iter().filter(|o| o.mesh().is_some()).map(|o| o.id).collect();
                    app.scene.remove(&cubes);
                    app.new_2d_animation();
                    let id = app.active().unwrap();
                    let circle = |c: Vec3, r: f32, n: usize| -> Vec<PencilPoint> { (0..n).map(|i| { let a = i as f32 / n as f32 * std::f32::consts::TAU; PencilPoint::new(c + Vec3::new(a.cos() * r, 0.0, a.sin() * r), 0.6 + 0.4 * (a * 3.0).sin().abs()) }).collect() };
                    if let Some(atlas_core::scene::ObjKind::Pencil(p)) = app.scene.get_mut(id).map(|o| &mut o.kind) {
                        // Frame 1: a sun with a face; frame 5: the sun moved.
                        for (f, dx) in [(1.0, 0.0), (5.0, 0.6)] {
                            let fill = p.layers[0].key_for_drawing(f, false);
                            let mut body = Stroke::new([0.0, 0.0, 0.0, 0.0], 0.02);
                            body.points = circle(Vec3::new(dx, 0.0, 0.0), 1.0, 48);
                            body.cyclic = true;
                            body.fill = Some([1.0, 0.78, 0.2, 1.0]);
                            fill.strokes.push(body);
                            let lines = p.layers[1].key_for_drawing(f, false);
                            let mut outline = Stroke::new([0.08, 0.05, 0.05, 1.0], 0.035);
                            outline.points = circle(Vec3::new(dx, 0.0, 0.0), 1.0, 48);
                            outline.cyclic = true;
                            lines.strokes.push(outline);
                            for ex in [-0.35, 0.35] {
                                let mut eye = Stroke::new([0.08, 0.05, 0.05, 1.0], 0.06);
                                eye.points = vec![PencilPoint::new(Vec3::new(dx + ex, 0.0, 0.3), 1.0), PencilPoint::new(Vec3::new(dx + ex, 0.0, 0.15), 1.0)];
                                lines.strokes.push(eye);
                            }
                            let mut smile = Stroke::new([0.08, 0.05, 0.05, 1.0], 0.04);
                            smile.points = (0..=12).map(|i| { let a = std::f32::consts::PI * (1.15 + 0.7 * i as f32 / 12.0); PencilPoint::new(Vec3::new(dx + a.cos() * 0.55, 0.0, a.sin() * 0.55), 0.3 + 0.7 * (std::f32::consts::PI * i as f32 / 12.0).sin()) }).collect();
                            lines.strokes.push(smile);
                            for k in 0..8 {
                                let a = k as f32 / 8.0 * std::f32::consts::TAU;
                                let mut ray = Stroke::new([0.95, 0.45, 0.1, 1.0], 0.04);
                                ray.points = vec![PencilPoint::new(Vec3::new(dx + a.cos() * 1.2, 0.0, a.sin() * 1.2), 1.0), PencilPoint::new(Vec3::new(dx + a.cos() * 1.6, 0.0, a.sin() * 1.6), 0.2)];
                                lines.strokes.push(ray);
                            }
                        }
                        p.onion.before = 1;
                    }
                    app.set_frame(5.0);
                    app.ui_state.props_tab = crate::app::PropsTab::Data;
                    app.frame_selected();
                    if setup == "pencil-render" {
                        app.set_object_mode();
                        app.shading = crate::render::Shading::Material;
                    }
                }
                "skin-move" => {
                    // A skinned arm: turning the wrist must not leave a
                    // second (rest) copy of the hand behind.
                    use atlas_core::glam::Vec3;
                    let cube = app.scene.objects.iter().find(|o| o.mesh().is_some()).map(|o| o.id).unwrap();
                    if let Some(o) = app.scene.get_mut(cube) {
                        o.location = Vec3::new(0.5, 0.0, 1.38);
                        o.scale = Vec3::new(0.34, 0.05, 0.05);
                    }
                    if let Some(m) = app.scene.get_mut(cube).and_then(|o| o.mesh_mut()) {
                        *m = atlas_core::primitives::uv_sphere(48, 16, 1.0);
                    }
                    app.add_human_rig();
                    let aid = app.active().unwrap();
                    app.rig_ui.skin_method = crate::ui_rig::SkinMethod::FastDistance;
                    app.parent_mesh_to_armature(cube, aid);
                    app.select_only(aid);
                    app.toggle_pose();
                    let mut hand = 0;
                    if let Some(a) = app.scene.get_mut(aid).and_then(|o| o.armature_mut()) {
                        let lo = a.bones.iter().position(|b| b.name == "LowerArm.L").unwrap();
                        hand = a.bones.iter().position(|b| b.name == "Hand.L").unwrap();
                        a.bones[lo].rot = Vec3::new(0.0, 0.0, 50.0);
                        a.bones[hand].rot = Vec3::new(0.0, 40.0, 0.0);
                    }
                    app.active_bone = Some(hand);
                    app.pose_sel = [hand].into_iter().collect();
                    app.frame_selected();
                }
                "pose-move" => {
                    // Rotate the left upper arm in Pose Mode: it must show once.
                    let cubes: Vec<_> = app.scene.objects.iter().filter(|o| o.mesh().is_some()).map(|o| o.id).collect();
                    app.scene.remove(&cubes);
                    app.add_human_rig();
                    let id = app.active().unwrap();
                    let mut arm = 0;
                    if let Some(a) = app.scene.get_mut(id).and_then(|o| o.armature_mut()) {
                        arm = a.bones.iter().position(|b| b.name == "UpperArm.L").unwrap_or(0);
                        a.bones[arm].loc = atlas_core::glam::Vec3::new(0.0, 0.15, 0.1);
                    }
                    app.toggle_pose();
                    app.active_bone = Some(arm);
                    app.pose_sel = [arm].into_iter().collect();
                    app.frame_selected();
                }
                "controls" => {
                    // A bare imported skeleton (Mixamo names, no IK, no shapes).
                    let cubes: Vec<_> = app.scene.objects.iter().filter(|o| o.mesh().is_some()).map(|o| o.id).collect();
                    app.scene.remove(&cubes);
                    app.add_human_rig();
                    let id = app.active().unwrap();
                    if let Some(a) = app.scene.get_mut(id).and_then(|o| o.armature_mut()) {
                        a.ik.clear();
                        for b in &mut a.bones {
                            b.shape = atlas_core::rig::BoneShape::Stick;
                            b.shape_color = None;
                            let side = if b.name.ends_with(".L") { "Left" } else if b.name.ends_with(".R") { "Right" } else { "" };
                            let stem = b.name.trim_end_matches(".L").trim_end_matches(".R").replace("UpperLeg", "UpLeg").replace("LowerLeg", "Leg").replace("UpperArm", "Arm").replace("LowerArm", "ForeArm");
                            b.name = format!("mixamorig:{side}{stem}");
                        }
                    }
                    app.create_controls();
                    app.ui_state.props_tab = crate::app::PropsTab::Data;
                    app.frame_selected();
                }
                "animal-rig" => {
                    let cubes: Vec<_> = app.scene.objects.iter().filter(|o| o.mesh().is_some()).map(|o| o.id).collect();
                    app.scene.remove(&cubes);
                    let mut m = atlas_core::primitives::cube(1.0);
                    for p in &mut m.verts {
                        *p = *p * atlas_core::glam::Vec3::new(1.8, 0.45, 0.6) + atlas_core::glam::Vec3::new(0.0, 0.0, 1.0);
                    }
                    let id = app.scene.add(atlas_core::scene::Object::new(0, "Body", atlas_core::scene::ObjKind::Mesh(atlas_core::mesh::MeshRef::new(m))));
                    app.select_only(id);
                    app.add_animal_rig();
                    app.toggle_pose();
                    app.active_bone = Some(0);
                    app.ui_state.props_tab = crate::app::PropsTab::Data;
                    app.frame_selected();
                }
                "bone-shapes" => {
                    use atlas_core::rig::BoneShape;
                    let cubes: Vec<_> = app.scene.objects.iter().filter(|o| o.mesh().is_some()).map(|o| o.id).collect();
                    app.scene.remove(&cubes);
                    app.add_human_rig();
                    let id = app.active().unwrap();
                    if let Some(a) = app.scene.get_mut(id).and_then(|o| o.armature_mut()) {
                        for b in &mut a.bones {
                            let n = b.name.to_lowercase();
                            (b.shape, b.shape_size, b.shape_color) = if n == "hips" {
                                (BoneShape::Circle, 3.0, Some([1.0, 0.75, 0.2]))
                            } else if n == "chest" {
                                (BoneShape::Circle, 2.2, None)
                            } else if n == "head" {
                                (BoneShape::Sphere, 1.2, None)
                            } else if n.starts_with("foot") {
                                (BoneShape::Box, 1.2, Some([1.0, 0.35, 0.35]))
                            } else if n.starts_with("hand") {
                                (BoneShape::Diamond, 1.0, Some([0.35, 0.6, 1.0]))
                            } else {
                                (b.shape, b.shape_size, b.shape_color)
                            };
                        }
                    }
                    app.toggle_pose();
                    app.active_bone = Some(0);
                    app.ui_state.props_tab = crate::app::PropsTab::Data;
                    app.frame_selected();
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
                "shape" | "expressions" => {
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
                    if setup.contains("expressions") {
                        app.rig_ui.expression_name = "Smile".into();
                        app.scene.capture_expression(id, "Smile");
                        if let Some(o) = app.scene.get_mut(id) { o.shape_keys.keys[0].value = 0.; }
                        app.scene.capture_expression(id, "Rest");
                        let expression = app.scene.get(id).unwrap().expressions[0].clone();
                        let missing = app.scene.apply_expression(id, &expression);
                        eprintln!("SELFTEST expressions: saved Smile and Rest, reapplied Smile; unmatched={}", missing.len());
                    }
                    app.ui_state.props_tab = crate::app::PropsTab::Data;
                    app.frame_selected();
                }
                "weights" => {
                    // Skinned cube in Edit Mode showing the weights of the top bone.
                    let cube = app.active().unwrap();
                    app.scene.cursor = atlas_core::glam::Vec3::new(0.0, 0.0, -1.0);
                    app.add_armature();
                    let aid = app.active().unwrap();
                    app.toggle_edit();
                    app.extrude_bone();
                    app.set_object_mode();
                    app.parent_mesh_to_armature(cube, aid);
                    app.select_only(cube);
                    let top = app.scene.get(aid).and_then(|o| o.armature()).map(|a| a.bones[1].name.clone());
                    app.rig_ui.weight_bone = top;
                    app.toggle_edit();
                    app.edit_sel = [0, 1].into_iter().collect();
                    app.rig_ui.painting = true;
                    app.rig_ui.weight_value = 0.5;
                    app.assign_weight(true);
                    let mesh = app.scene.get(cube).unwrap().mesh().unwrap().clone();
                    let bone = app.rig_ui.weight_bone.clone().unwrap();
                    let dab = atlas_core::weights::Dab { center: mesh.verts[0], radius: 1.2, strength: 1., value: 1., brush: atlas_core::weights::Brush::Add, normalize: true, mirror: false };
                    app.scene.get_mut(cube).unwrap().skin.as_mut().unwrap().paint_dab(&mesh, &bone, &dab, &vec![true; mesh.verts.len()], &[]);
                    eprintln!("SELFTEST weights: applied Add dab; painted vertex weight={}", app.scene.get(cube).unwrap().skin.as_ref().unwrap().weight(&bone, 0));
                    app.ui_state.props_tab = crate::app::PropsTab::Data;
                    app.scene.cursor = atlas_core::glam::Vec3::ZERO;
                }
                "onion" | "graph" | "dope" => {
                    // The cube moves and turns between frames 1 and 40.
                    let id = app.scene.objects.iter().find(|o| o.mesh().is_some()).map(|o| o.id);
                    if let Some(id) = id {
                        app.selection = vec![id];
                        app.set_frame(1.0);
                        app.insert_key();
                        app.set_frame(40.0);
                        if let Some(o) = app.scene.get_mut(id) {
                            o.location += atlas_core::glam::Vec3::new(4.0, 2.0, 1.5);
                            o.rotation.z += 90.0;
                        }
                        app.insert_key();
                        app.commit();
                        app.set_frame(20.0);
                    }
                    if part == "onion" {
                        app.prefs.onion.enabled = true;
                        app.prefs.onion.step = 5;
                    } else if part == "dope" {
                        app.prefs.show_timeline = true;
                        app.prefs.adaptive_timeline = true;
                        app.dope.open = true;
                        app.dope.paths = true;
                        app.dope.all = true;
                        app.set_frame(20.0);
                        app.scene.add_marker(1);
                        let m = app.scene.add_marker(40);
                        app.scene.markers[m].name = "Close-up".into();
                        crate::dopesheet::bind_camera(app);
                        app.commit();
                        if let Some(id) = id {
                            for (path, idx) in [("location.0", 1), ("location.1", 1), ("rotation.2", 0)] {
                                app.graph.selected.insert(crate::graph_editor::KeyRef { obj: id, path: path.into(), idx });
                            }
                        }
                    } else {
                        app.graph.open = true;
                        app.prefs.show_timeline = true;
                        app.prefs.adaptive_timeline = true;
                        if let Some(id) = id {
                            app.graph.selected.insert(crate::graph_editor::KeyRef { obj: id, path: "location.0".into(), idx: 1 });
                        }
                    }
                }
                "glb" => app.glb_export_dialog(),
                "outliner3000" => {
                    // 3 000 objects (linked cubes) for the outliner timing: see `outliner_timing`.
                    app.add_primitive(atlas_core::primitives::Primitive::Cube);
                    let src = app.active().unwrap();
                    let base = app.scene.get(src).unwrap().clone();
                    for i in 0..2999 {
                        let mut o = base.clone();
                        o.name = format!("Cube {i}");
                        o.location.x = (i % 50) as f32;
                        o.location.y = (i / 50) as f32;
                        app.scene.add(o);
                    }
                    app.ui_state.props_tab = crate::app::PropsTab::Object;
                    app.prefs.show_sidebar = true;
                    app.prefs.adaptive_side = 1;
                    app.ui_state.ux.panel_hint = Some(crate::ux::PanelHint::Outliner);
                }
                "outliner" => {
                    app.prefs.show_sidebar = true;
                    app.prefs.adaptive_side = 1;
                    app.ui_state.ux.panel_hint = Some(crate::ux::PanelHint::Outliner);
                }
                "collections" => {
                    // Props collection with a linked pair, an instance and a hidden collection.
                    app.new_collection(Some("Props"), Some(String::new()));
                    app.add_primitive(atlas_core::primitives::Primitive::Cube);
                    app.duplicate_linked();
                    app.xform = None;
                    let id = app.active().unwrap();
                    app.scene.get_mut(id).unwrap().location = atlas_core::glam::Vec3::new(-2.5, 0.0, 0.0);
                    app.add_collection_instance("Props");
                    let inst = app.active().unwrap();
                    app.scene.get_mut(inst).unwrap().location = atlas_core::glam::Vec3::new(0.0, 4.0, 0.0);
                    app.scene.get_mut(inst).unwrap().collection = String::new();
                    app.new_collection(Some("Hidden"), Some(String::new()));
                    app.scene.collection_mut("Hidden").unwrap().visible = false;
                    app.ui_state.active_col = "Props".into();
                    app.shading = crate::render::Shading::Material;
                }
                "script" => {
                    app.script.editor = atlas_core::addon::EXAMPLE.to_string();
                    app.script.name = "row_of_cubes".into();
                                        crate::ui_script::open_editor(app, false);
                    crate::ui_script::run_editor(app);
                    let src = "let n = objects().len(); n * 2".to_string();
                    let opts = atlas_core::script::Options::default();
                    app.script.log.push(("> objects().len() * 2".into(), false));
                    crate::ui_script::run_source(app, &src, &opts, true, "Console");
                    app.script.log.push(("Console: Function not found: nope () (line 1, position 1)".into(), true));
                }
                "addon-palette" => app.ui_state.palette = Some("row".into()),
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
                "lightfx" => {
                    // A window-shaped spotlight on a floor, flickering; its panel open.
                    use atlas_core::cinema::{FlickerStyle, Gobo};
                    use atlas_core::glam::Vec3;
                    use atlas_core::scene::LightKind;
                    let floor = atlas_core::scene::Object::new(0, "Floor", atlas_core::scene::ObjKind::Mesh(atlas_core::mesh::MeshRef::new(atlas_core::primitives::plane(12.0))));
                    app.add_object(floor, "Add");
                    app.add_light(LightKind::Spot);
                    let l = app.active().unwrap();
                    let o = app.scene.get_mut(l).unwrap();
                    o.location = Vec3::new(0.0, -3.0, 5.0);
                    o.rotation = Vec3::new(20.0, 0.0, 0.0);
                    if let atlas_core::scene::ObjKind::Light(li) = &mut o.kind {
                        li.power = 4000.0;
                        li.spot_angle = 50.0;
                    }
                    o.light_fx.gobo = Gobo::Window;
                    o.light_fx.flicker.on = true;
                    o.light_fx.flicker.style = FlickerStyle::Candle;
                    app.shading = crate::render::Shading::Material;
                    app.ui_state.props_tab = crate::app::PropsTab::Data;
                }
                "queue" => {
                    use atlas_core::cinema::JobFormat;
                    app.scene.progressive.passes = 32;
                    app.queue_add_current(JobFormat::Png);
                    app.queue_add_current(JobFormat::Gif);
                    app.scene.render_queue.jobs[1].status = atlas_core::cinema::JobStatus::Done;
                    app.scene.render_queue.jobs[1].note = "/tmp/Atlas3D renders/scene.gif".into();
                    app.rq.open = true;
                    app.ui_state.props_tab = crate::app::PropsTab::Render;
                }
                "progressive" => {
                    use atlas_core::glam::Vec3;
                    // Real lens blur: a near and a far cube around the focused one.
                    let cam = app.scene.active_camera.unwrap();
                    if let Some(atlas_core::scene::ObjKind::Camera(c)) = app.scene.get_mut(cam).map(|o| &mut o.kind) {
                        c.dof.enabled = true;
                        c.dof.f_stop = 0.8;
                        c.dof.focus_distance = 8.0;
                    }
                    app.scene.look.enabled = true;
                    for y in [-4.0f32, 6.0] {
                        let cube = atlas_core::scene::Object::new(0, "Cube", atlas_core::scene::ObjKind::Mesh(atlas_core::mesh::MeshRef::new(atlas_core::primitives::cube(1.5))));
                        app.add_object(cube, "Add");
                        let a = app.active().unwrap();
                        app.scene.get_mut(a).unwrap().location = Vec3::new(1.0, y, 0.5);
                    }
                    app.scene.progressive.passes = 24;
                    app.scene.render.width = 480;
                    app.scene.render.height = 270;
                    app.ui_state.props_tab = crate::app::PropsTab::Render;
                    app.start_render(false);
                }
                "camformat" | "camformat-cam" => {
                    // Camera view with the frame guides; a second, vertical camera.
                    use atlas_core::cam_format::{CameraFormat, SensorFit};
                    app.scene.frame_guides.thirds = true;
                    app.scene.frame_guides.safe = true;
                    app.add_camera();
                    let tall = app.active().unwrap();
                    if let Some(atlas_core::scene::ObjKind::Camera(c)) = app.scene.get_mut(tall).map(|o| &mut o.kind) {
                        c.format = Some(CameraFormat::new(1080, 1920, SensorFit::Auto));
                    }
                    app.scene.get_mut(tall).unwrap().name = "Vertical camera".into();
                    if part == "camformat" {
                        app.scene.active_camera = Some(tall);
                        app.camera_view = true;
                        app.ui_state.props_tab = crate::app::PropsTab::Render;
                    } else {
                        app.select_only(tall);
                        app.ui_state.props_tab = crate::app::PropsTab::Data;
                    }
                }
                "render" => app.start_render(false),
                "reallight" => {
                    // Realistic lighting panel: every new effect on, Material Preview.
                    let l = &mut app.scene.look;
                    l.enabled = true;
                    l.shadows = true;
                    l.ssr = true;
                    l.ssgi = true;
                    l.contact_shadows = true;
                    l.volumetric = true;
                    app.shading = crate::render::Shading::Material;
                    app.ui_state.props_tab = crate::app::PropsTab::Render;
                }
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
                "geo" => {
                    app.add_primitive(atlas_core::primitives::Primitive::Cylinder);
                    let id = app.active().unwrap();
                    if let Some(g) = app.scene.get_mut(id).and_then(|o| o.geo.as_mut()) {
                        g.deform = 0.5;
                        g.twist = 90.0;
                        g.radius2 = 0.5;
                    }
                    let g = app.scene.get(id).unwrap().geo.clone().unwrap();
                    app.scene.get_mut(id).unwrap().kind = atlas_core::scene::ObjKind::Mesh(atlas_core::mesh::MeshRef::new(g.build_mesh()));
                    app.ui_state.geo_open = true;
                }
                "water" => {
                    app.add_water(atlas_core::world::WaterPreset::Sea);
                    app.set_frame(30.0);
                }
                "terrain" => app.add_terrain(atlas_core::world::TerrainPreset::Mountains),
                "record" => {
                    app.set_frame(12.0);
                    app.recorder.demo(12);
                    app.playing = true;
                }
                "mobile" | "mobileport" => {
                    app.prefs.ui_style = crate::ui::shell::UiStyle::Mobile;
                    let size = if part == "mobile" { egui::vec2(1000.0, 520.0) } else { egui::vec2(460.0, 900.0) };
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
                }
                "adaptive-properties" => {
                    app.prefs.show_sidebar = true;
                    app.prefs.adaptive_side = 2;
                    app.ui_state.ux.panel_hint = Some(crate::ux::PanelHint::Properties);
                }
                "adaptive-timeline" => {
                    app.prefs.show_timeline = true;
                    app.prefs.adaptive_timeline = true;
                    app.ui_state.ux.panel_hint = Some(crate::ux::PanelHint::Timeline);
                }
                "phone" => {
                    app.prefs.ui_style = crate::ui::shell::UiStyle::Mobile;
                    app.prefs.touch = true;
                }
                "placing" => {
                    app.add_primitive(atlas_core::primitives::Primitive::Cube);
                    app.place_on_tap = true;
                }
                "mobileprops" => {
                    app.prefs.show_sidebar = true;
                    app.prefs.adaptive_side = 2;
                    app.ui_state.ux.panel_hint = Some(crate::ux::PanelHint::Properties);
                }
                "mobiletl" => {
                    app.prefs.show_timeline = true;
                    app.prefs.adaptive_timeline = true;
                    app.ui_state.ux.panel_hint = Some(crate::ux::PanelHint::Timeline);
                }
                "desktop" => app.prefs.touch = false,
                "touch" => {
                    app.prefs.touch = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(1000.0, 520.0)));
                },
                "compact" => ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(900.0, 480.0))),
                "stats" => app.prefs.show_stats = true,
                "lowres" => app.prefs.view_res = 0.5,
                "report" => app.open_bug_report(ctx),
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
                "homebg" => app.prefs.home_bg = std::env::var("ATLAS_BG").unwrap_or_default(),
                "mainmenu" => crate::ui::mobile_menu::open(ctx, crate::ui::mobile_menu::MenuKind::Main),
                "lowview" => {
                    // Low camera over the floor: checks the grid towards the horizon.
                    app.view.pitch = std::env::var("ATLAS_PITCH").ok().and_then(|v| v.parse().ok()).unwrap_or(0.12);
                    app.view.dist = std::env::var("ATLAS_DIST").ok().and_then(|v| v.parse().ok()).unwrap_or(18.0);
                }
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
                "prefs" | "prefsfav" | "prefskeys" | "prefsperf" | "prefssave" | "prefsview" => {
                    app.ui_state.prefs_open = true;
                    app.prefs.addons_on.push("row_of_cubes".into());
                    if let Some(d) = crate::ui_script::addons_dir() {
                        let _ = std::fs::create_dir_all(&d);
                        let _ = std::fs::write(d.join("row_of_cubes.rhai"), atlas_core::addon::EXAMPLE);
                        let _ = std::fs::write(d.join("export_notes.rhai"), "// name: Export Notes\n// description: Writes the object names to a file.\n// permissions: files\n");
                    }
                    crate::ui_script::reload(app);
                    app.ui_state.ux.prefs_tab = if setup.contains("prefskeys") { 5 } else if setup.contains("prefsfav") { 4 } else if setup.contains("prefsperf") { 2 } else if setup.contains("prefssave") { 3 } else if setup.contains("prefsview") { 1 } else { 0 };
                    app.prefs.favorites = ["Duplicate", "Extrude", "FrameSelected"].map(String::from).to_vec();
                    app.prefs.keymap.set("Duplicate", &atlas_core::ux::Combo::new(false, true, false, "C"));
                    crate::actions::set_keymap(&app.prefs.keymap);
                }
                "ws_model" => crate::ux::apply_workspace(app, atlas_core::ux::Workspace::Modeling),
                "ws_anim" => crate::ux::apply_workspace(app, atlas_core::ux::Workspace::Animation),
                "ws_render" => crate::ux::apply_workspace(app, atlas_core::ux::Workspace::Render),
                "bake" => {
                    app.add_primitive(atlas_core::primitives::Primitive::Cube);
                    app.bake.settings.size = 256;
                    app.bake.open = true;
                    crate::ui_bake::start(app);
                }
                "pcf" => {
                    let p = std::env::var("ATLAS_PCF").unwrap_or("/tmp/test.pcf".to_string());
                    let p = std::path::PathBuf::from(p);
                    if p.exists() {
                        app.import_pcf(&p);
                        app.set_frame(48.0);
                        app.ui_state.props_tab = crate::app::PropsTab::Data;
                    }
                }
                "cinema" => {
                    // Camera looks at the cube with an earthquake shake, plus a dust cloud.
                    use atlas_core::camera_fx::ShakeStyle;
                    let cube = app.scene.objects.first().map(|o| o.id).unwrap();
                    let cam = app.scene.active_camera.unwrap();
                    app.scene.get_mut(cube).unwrap().location = atlas_core::glam::Vec3::new(1.5, 1.0, 0.5);
                    app.add_effect(atlas_core::particles::FxPreset::DustCloud);
                    app.select_only(cube);
                    app.camera_rig_to_active(false);
                    app.select_only(cam);
                    app.set_shake(Some(ShakeStyle::Earthquake));
                    app.set_frame(36.0);
                    app.camera_view = std::env::var("ATLAS_CAMVIEW").is_ok();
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
                "constraints" => {
                    use atlas_core::constraints::{Constraint, ConstraintKind, Driver};
                    use atlas_core::glam::Vec3;
                    use atlas_core::primitives::Primitive;
                    app.add_primitive(Primitive::Cube);
                    let lever = app.active().unwrap();
                    app.scene.get_mut(lever).unwrap().name = "Lever".into();
                    app.add_primitive(Primitive::Cube);
                    let door = app.active().unwrap();
                    let o = app.scene.get_mut(door).unwrap();
                    o.name = "Door".into();
                    o.location = Vec3::new(3.0, 0.0, 0.0);
                    o.constraints.push(Constraint::new(ConstraintKind::LimitLocation {
                        axes: [true, true, true],
                        min: Vec3::new(-5.0, -5.0, 0.0),
                        max: Vec3::new(5.0, 5.0, 5.0),
                    }));
                    o.constraints.push(Constraint::new(ConstraintKind::TrackTo { target: Some(lever), axis: atlas_core::constraints::AimAxis::PosY }));
                    o.drivers.push(Driver {
                        prop: "rotation.2".into(),
                        source: Some(lever),
                        source_prop: "rotation.2".into(),
                        expr: "x * 2".into(),
                        enabled: true,
                    });
                    app.ui_state.props_tab = crate::app::PropsTab::Constraints;
                }
                "drivers" => {
                    if let Some(o) = app.active().and_then(|id| app.scene.get_mut(id)) {
                        o.constraints.clear();
                      }
                  }
                "sim" => {
                    use atlas_core::forces::FieldKind;
                    use atlas_core::glam::Vec3;
                    use atlas_core::joints::JointKind;
                    use atlas_core::physics::BodyKind;
                    use atlas_core::primitives::Primitive;
                    app.add_primitive(Primitive::Plane);
                    let fl = app.active().unwrap();
                    let o = app.scene.get_mut(fl).unwrap();
                    o.scale = Vec3::new(6.0, 6.0, 1.0);
                    o.physics = BodyKind::Passive;
                    // Soft ball.
                    app.add_primitive(Primitive::UvSphere);
                    let jelly = app.active().unwrap();
                    let o = app.scene.get_mut(jelly).unwrap();
                    o.location = Vec3::new(-2.5, 0.0, 3.0);
                    o.sim.soft = Some(atlas_core::softbody::SoftBody::default());
                    // Fluid block.
                    app.add_primitive(Primitive::Cube);
                    let water = app.active().unwrap();
                    let o = app.scene.get_mut(water).unwrap();
                    o.location = Vec3::new(1.5, 0.0, 1.6);
                    o.scale = Vec3::splat(0.8);
                    o.material.base_color = [0.2, 0.5, 0.95, 1.0];
                    o.sim.fluid = Some(atlas_core::fluid::Fluid { quality: atlas_core::fluid::Quality::Low, ..Default::default() });
                    // A door on a hinge, and a wind field.
                    app.add_primitive(Primitive::Cube);
                    let door = app.active().unwrap();
                    let o = app.scene.get_mut(door).unwrap();
                    o.location = Vec3::new(0.0, 3.0, 2.0);
                    o.scale = Vec3::new(0.1, 0.6, 1.0);
                    o.physics = BodyKind::Active;
                    app.select_only(door);
                    app.add_joint(JointKind::Hinge);
                    app.add_force_field(FieldKind::Wind);
                    let w = app.active().unwrap();
                    let o = app.scene.get_mut(w).unwrap();
                    o.location = Vec3::new(-4.0, 3.0, 2.0);
                    o.rotation = Vec3::new(0.0, 90.0, 0.0);
                    app.bake_physics();
                    app.set_frame(40.0);
                    app.select_only(jelly);
                    app.ui_state.props_tab = crate::app::PropsTab::Object;
                }
                "simhelper" => {
                    // Select the joint's Empty and show its Data tab.
                    if let Some(id) = app.scene.objects.iter().find(|o| o.sim.joint.is_some()).map(|o| o.id) {
                        app.select_only(id);
                        app.ui_state.props_tab = crate::app::PropsTab::Data;
                    }
                }
                "uv" | "uv-advanced" => {
                    app.uv_open = true;
                    // Spread the islands so the screenshot shows more than one.
                    let id = app.active().unwrap();
                    if let Some(m) = app.scene.get_mut(id).and_then(|o| o.mesh_mut()) {
                        if part == "uv-advanced" { m.unwrap_seams(None, 0.02); } else { m.unwrap_smart(None); }
                    }
                    app.uv_stretch = part == "uv-advanced";
                    app.uv_sel = [(0, 0), (0, 1), (0, 2), (0, 3)].into_iter().collect();
                }
                "sculpt" => app.toggle_sculpt(),
                "paint" | "paintvtx" => {
                    // A dense mesh to paint on (a cube would have 8 vertices).
                    let id = app.active().unwrap();
                    if let Some(m) = app.scene.get_mut(id).and_then(|o| o.mesh_mut()) {
                        for _ in 0..3 {
                            *m = m.subdivide(false);
                        }
                    }
                    let t = if part == "paintvtx" { crate::paint_tool::PaintTarget::Vertex } else { crate::paint_tool::PaintTarget::Texture };
                    app.toggle_paint(t);
                }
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
                p if p.starts_with("look-") => crate::ui_look::selftest(app, p),
                // Benchmark scenes: `heavy` = about 600k triangles in 12 spheres
                // (made here, no user files); `orbit` turns the camera every frame.
                "heavy" => {
                    for i in 0..12 {
                        let mesh = atlas_core::primitives::uv_sphere(200, 125, 0.9);
                        let mut o = atlas_core::scene::Object::new(0, format!("Heavy {i}"), atlas_core::scene::ObjKind::Mesh(atlas_core::mesh::MeshRef::new(mesh)));
                        o.location = atlas_core::glam::Vec3::new((i % 4) as f32 * 2.2 - 3.3, (i / 4) as f32 * 2.2 - 2.2, 0.9);
                        app.scene.add(o);
                    }
                    app.view.dist = 12.0;
                }
                // 3000 small objects: what costs the processor, not the graphics chip.
                "many" => {
                    for i in 0..3000 {
                        let mesh = atlas_core::primitives::uv_sphere(8, 6, 0.12);
                        let mut o = atlas_core::scene::Object::new(0, format!("Many {i}"), atlas_core::scene::ObjKind::Mesh(atlas_core::mesh::MeshRef::new(mesh)));
                        o.location = atlas_core::glam::Vec3::new((i % 55) as f32 * 0.4 - 11.0, (i / 55) as f32 * 0.4 - 11.0, 0.2 + (i % 7) as f32 * 0.1);
                        app.scene.add(o);
                    }
                    app.view.dist = 25.0;
                }
                p if p.starts_with("profile-") => {
                    let name = &p["profile-".len()..];
                    if let Some(prof) = atlas_core::perf::Profile::ALL.into_iter().find(|q| q.name().to_ascii_lowercase().starts_with(name)) {
                        app.prefs.quality_auto = false;
                        crate::stability::apply_profile(app, prof);
                    }
                }
                "low" => app.prefs.render_quality = atlas_core::look::Quality::Low,
                "medium" => app.prefs.render_quality = atlas_core::look::Quality::Medium,
                _ => {}
            }
        }
        crate::theme::apply(ctx, &app.prefs);
    }
    if frame == 10 && setup == "rigrotation" {
        use atlas_core::glam::{Mat4, Quat, Vec3};
        app.add_armature();
        let aid = app.active().unwrap();
        if let Some(a) = app.scene.get_mut(aid).and_then(|o| o.armature_mut()) {
            a.bones[0].rest_matrix = Some(Mat4::from_rotation_x(0.8));
        }
        app.toggle_pose();
        app.pose_sel = [0].into_iter().collect();
        app.active_bone = Some(0);
        let before = app.scene.get(aid).unwrap().armature().unwrap().posed_endpoints()[0];
        let delta = Quat::from_rotation_y(0.4);
        app.pose_bones(crate::viewport::XKind::Rotate, aid, &[0],
            &[(Vec3::ZERO, Quat::IDENTITY, Vec3::ONE)], Mat4::from_quat(delta));
        let after = app.scene.get(aid).unwrap().armature().unwrap().posed_endpoints()[0];
        assert!((after.1 - after.0).abs_diff_eq(delta * (before.1 - before.0), 1e-5));
        eprintln!("SELFTEST rigrotation: imported rest frame world rotation passed");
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
        // Deleting a bone keeps the next bone's animation on that bone.
        app.select_only(aid);
        app.toggle_edit();
        app.edit_sel = [1].into_iter().collect();
        app.delete_bones();
        app.set_object_mode();
        let paths: Vec<String> = app.scene.get(aid).unwrap().action.curves.keys().cloned().collect();
        eprintln!("RIGOPS curves after deleting bone 1: {paths:?} (expect bone.1.*, no bone.2.*)");
        app.commit();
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
    if frame == 10 && setup.contains("modeling") {
        use crate::actions::Act;
        let id = app.active().unwrap();
        if app.mode != crate::app::Mode::Edit { Act::ToggleEdit.run(app, ctx); }
        Act::EdgeMode.run(app, ctx);
        app.edit_edges = [(0, 1)].into_iter().collect();
        Act::LoopCut.run(app, ctx);
        app.commit();
        assert_eq!(app.active_object().unwrap().mesh().unwrap().faces.len(), 10);
        app.undo();
        assert_eq!(app.active_object().unwrap().mesh().unwrap().faces.len(), 6);
        app.redo();
        assert_eq!(app.active_object().unwrap().mesh().unwrap().faces.len(), 10);
        Act::Bevel.run(app, ctx);
        app.commit();
        assert!(app.active_object().unwrap().mesh().unwrap().faces.len() > 10);
        app.undo();
        Act::SubdivideSmooth.run(app, ctx);
        assert!(app.active_object().unwrap().mesh().unwrap().smooth);
        Act::ToggleEdit.run(app, ctx);
        app.add_primitive(atlas_core::primitives::Primitive::Cube);
        let second = app.active().unwrap();
        app.selection = vec![id, second];
        Act::Group.run(app, ctx);
        app.select_only(id);
        assert_eq!(app.selection.len(), 2);
        Act::Ungroup.run(app, ctx);
        app.select_only(id);
        assert_eq!(app.selection.len(), 1);
        Act::ToggleSnap.run(app, ctx);
        assert!(app.snap);
        Act::ToggleEdit.run(app, ctx);
        Act::EdgeMode.run(app, ctx);
        eprintln!("SELFTEST modeling: loop cut, undo/redo, bevel, subdivision, groups and snap OK");
    }
    if frame == 12 && setup.contains("reportsave") {
        crate::stability::save_report_file(app, ctx);
    }
    if frame == 10 && setup.split(',').any(|p| p == "ops") {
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
        app.set_edit_sel_mode(crate::app::EditSelMode::Face);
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
    if frame == 12 && setup.contains("paint") {
        // Real strokes through the viewport code path.
        let eye = app.last_eye.unwrap();
        let c = eye.project(atlas_core::glam::Vec3::ZERO).unwrap_or_default();
        app.paint.size = 9.0;
        for (i, col) in [[0.9, 0.1, 0.1, 1.0], [0.1, 0.5, 0.95, 1.0], [0.95, 0.85, 0.1, 1.0]].into_iter().enumerate() {
            app.paint.color = col;
            let y = c.y - 16.0 + i as f32 * 16.0;
            crate::paint_tool::debug_stroke(app, &eye, atlas_core::glam::Vec2::new(c.x - 28.0, y), atlas_core::glam::Vec2::new(c.x + 12.0, y + 8.0));
            app.commit();
        }
        let id = app.active().unwrap();
        let o = app.scene.get(id).unwrap();
        eprintln!(
            "SELFTEST paint: texture={} vertex_colors={} undo_steps={}",
            !o.material.base_tex.empty(),
            o.mesh().unwrap().has_vcolors(),
            app.history.can_undo()
        );
    }
    if frame == 10 && setup.split(',').any(|p| p == "opsuv") {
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
    if frame == 10 && setup.contains("nodes") {
        use atlas_core::nodes::{NodeGraph, NodeKind};
        if let Some(id) = app.active() {
            let mut g = NodeGraph::default_material();
            let p = g.principled().unwrap().id;
            let n = g.add_node(NodeKind::Noise, [-420.0, 20.0]).unwrap();
            let r = g.add_node(NodeKind::ColorRamp, [-210.0, 20.0]).unwrap();
            let c = g.add_node(NodeKind::TexCoord, [-620.0, 60.0]).unwrap();
            g.node_mut(r).unwrap().ramp = vec![(0.2, [0.05, 0.1, 0.3, 1.0]), (0.6, [0.9, 0.5, 0.1, 1.0]), (1.0, [1.0, 0.95, 0.8, 1.0])];
            g.connect(c, 0, n, 0).unwrap();
            g.connect(n, 0, r, 0).unwrap();
            g.connect(r, 0, p, 0).unwrap();
            g.add_frame(&[n, r], "Lava");
            let o = app.scene.get_mut(id).unwrap();
            crate::ui_nodes::apply_material(&g, &mut o.material);
            o.material.nodes = Some(g);
            app.node_editor.open = true;
            app.node_editor.fit = true;
        }
    }
    if frame == 10 && setup.contains("realcam") {
        app.apply_look(atlas_core::look::LookPreset::RealCamera);
        app.ui_state.props_tab = crate::app::PropsTab::Render;
        app.prefs.show_sidebar = true;
        app.prefs.show_timeline = false;
        app.prefs.adaptive_timeline = false;
    }
    if frame == 10 && setup.contains("helpdoc") {
        app.ui_state.help_open = true;
        app.ui_state.help_filter = "agrupar".into();
        app.prefs.simple_ui = setup.contains("simple");
        let ids: Vec<_> = app.scene.objects.iter().map(|o| o.id).collect();
        app.selection = ids.iter().take(2).copied().collect();
        app.group_selection();
        eprintln!("SELFTEST helpdoc: groups={:?}", app.scene.objects.iter().map(|o| o.group.clone()).collect::<Vec<_>>());
    }
    if frame == 10 && setup.contains("selection") {
        let ids: Vec<_> = app.scene.objects.iter().map(|o| o.id).collect();
        app.selection = ids.iter().take(2).copied().collect();
        app.save_selection_set();
        app.select_same_kind();
        app.ui_state.sel.open = true;
        eprintln!("SELFTEST selection: {} selected, {} sets", app.selection.len(), app.scene.sel_sets.len());
    }
    if frame == 10 && setup.contains("material-editor") {
        let id = app.active().unwrap();
        let eye = app.view.eye(atlas_core::glam::Vec2::ZERO, atlas_core::glam::Vec2::splat(400.));
        let before = app.build_desc(&eye, true).items.len();
        let opacity = app.scene.get(id).unwrap().opacity;
        app.scene.get_mut(id).unwrap().opacity = 0.;
        assert_eq!(app.build_desc(&eye, true).items.len() + 1, before);
        app.scene.get_mut(id).unwrap().opacity = opacity;
        eprintln!("SELFTEST materials: opacity zero excluded from final render; restored {} meshes", before);
    }
    // Windows that wait for the network can ask for a later picture.
    let shot_at = std::env::var("ATLAS_SHOT_AT").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(30);
    if frame == shot_at {
        let p = shot.clone().unwrap_or_else(|| "/tmp/atlas-ux.png".to_string());
        let crop = forced_screen().map(|v| egui::Rect::from_min_size(egui::Pos2::ZERO, v));
        let ppp = ctx.pixels_per_point();
        ctx.request_screenshot(move |img| {
            let img = screenshot_region(img, crop, ppp);
            let [w, h] = img.size;
            let px: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
            let _ = image::save_buffer(&p, &px, w as u32, h as u32, image::ExtendedColorType::Rgba8);
        });
    }
    if frame == shot_at + 10 && !bench {
        app.saved_marker();
        app.ui_state.allow_close = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

// A tiling window manager may ignore the requested window size. Never let
// ColorImage::region read across rows or beyond that smaller framebuffer.
fn screenshot_region(img: std::sync::Arc<egui::ColorImage>, crop: Option<egui::Rect>, ppp: f32) -> std::sync::Arc<egui::ColorImage> {
    match crop {
        Some(r) if r.max.x * ppp <= img.size[0] as f32 && r.max.y * ppp <= img.size[1] as f32 => std::sync::Arc::new(img.region(&r, Some(ppp))),
        Some(_) => {
            eprintln!("ATLAS_SHOT: requested region exceeds framebuffer {:?}; saving actual framebuffer", img.size);
            img
        }
        None => img,
    }
}

#[cfg(test)]
mod screenshot_tests {
    use super::*;
    #[test]
    fn crop_never_wraps_rows_or_exceeds_actual_framebuffer() {
        let img = std::sync::Arc::new(egui::ColorImage::new([2, 2], vec![egui::Color32::BLACK; 4]));
        for size in [egui::vec2(3.0, 1.0), egui::vec2(1.0, 3.0)] {
            let result = screenshot_region(img.clone(), Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)), 1.0);
            assert!(std::sync::Arc::ptr_eq(&img, &result));
        }
        let result = screenshot_region(img, Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1.0, 1.0))), 1.0);
        assert_eq!(result.size, [1, 1]);
    }
}
