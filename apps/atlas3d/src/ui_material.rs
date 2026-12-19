//! Dedicated material editor. Preview uses the same renderer as the scene.
use crate::{app::App, tr};
use atlas_core::{
    glam::{Mat4, Vec2},
    material_lib::{MaterialLibrary, SavedMaterial},
    pattern::{self, PatternKind},
    primitives::Primitive,
    scene::{Material, ObjId},
};
use eframe::egui;
use std::sync::Arc;

pub struct MaterialEditor {
    pub open: bool,
    shape: usize,
    spin: bool,
    angle: f32,
    kind: PatternKind,
    scale: f32,
    colors: [[f32; 4]; 2],
    name: String,
    library: MaterialLibrary,
    preview_mesh: Arc<crate::render::RenderMesh>,
}
impl Default for MaterialEditor {
    fn default() -> Self {
        Self {
            open: false,
            shape: 0,
            spin: true,
            angle: 0.0,
            kind: PatternKind::Checks,
            scale: 4.0,
            colors: [[0.08, 0.16, 0.3, 1.0], [0.9, 0.65, 0.2, 1.0]],
            name: String::new(),
            library: library_path()
                .map(|p| MaterialLibrary::load_from_path(&p))
                .unwrap_or_default(),
            preview_mesh: Arc::new(crate::render::RenderMesh::build(
                &Primitive::UvSphere.build(),
            )),
        }
    }
}
fn library_path() -> Option<std::path::PathBuf> {
    crate::platform::storage_dir().map(|p| p.join("materials.json"))
}

pub fn opacity_ui(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    let Some(o) = app.scene.get(id) else { return };
    let mut opacity = o.opacity;
    let frame = app.frame.round();
    let slot = crate::panels::key_slot(o, &["opacity"], frame);
    let key = crate::ui::primitives::prop_row(
        ui,
        Some(slot),
        tr("Insert a keyframe for this property on the current frame"),
        |ui, w| {
            crate::ui::scrub::elastic_scrub_w(
                ui,
                ("obj_opacity", id),
                tr("Object Opacity"),
                &mut opacity,
                0.0,
                1.0,
                0.01,
                "",
                false,
                Some(w),
            );
        },
    );
    if (opacity - o.opacity).abs() > 1e-6 {
        app.scene.get_mut(id).unwrap().opacity = opacity;
        app.label("Opacity");
    }
    if key {
        app.key_property(id, &["opacity"]);
    }
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    if !app.material_editor.open {
        return;
    }
    let mut open = true;
    let win = egui::Window::new(tr("Material Editor"))
        .open(&mut open)
        .default_size([820., 560.]);
    crate::ui::shell::mobile_constrain_window(ctx, win).show(ctx, |ui| {
            let Some(id) = app
                .active()
                .filter(|id| app.scene.get(*id).is_some_and(|o| o.mesh().is_some()))
            else {
                ui.label(tr("Select a mesh object to edit its material."));
                return;
            };
            let mut m = app.scene.get(id).unwrap().material.clone();
            ui.label(&app.scene.get(id).unwrap().name);
            let width = ui.available_width();
            if width >= 640. {
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(240.);
                        preview(app, ui, &m);
                    });
                    egui::ScrollArea::vertical()
                        .id_salt("material_controls")
                        .max_height(ui.available_height().max(180.))
                        .show(ui, |ui| {
                            ui.set_width((width - 260.).max(300.));
                            ui.vertical(|ui| controls(app, ui, id, &mut m));
                        });
                });
            } else {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    preview(app, ui, &m);
                    ui.vertical(|ui| controls(app, ui, id, &mut m));
                });
            }
            if app.scene.get(id).unwrap().material != m {
                app.scene.get_mut(id).unwrap().material = m;
                app.label("Material");
            }
        });
    app.material_editor.open = open;
}
fn controls(app: &mut App, ui: &mut egui::Ui, id: ObjId, m: &mut Material) {
    crate::ui::primitives::toggle_row(ui, tr("Toon shading"), &mut m.toon);
    if m.toon {
        toon_controls(ui, m);
    }
    ui.heading(tr("Base Color"));
    let mut hsv = egui::ecolor::Hsva::from(egui::Rgba::from_rgba_unmultiplied(
        m.base_color[0],
        m.base_color[1],
        m.base_color[2],
        m.base_color[3],
    ));
    if egui::color_picker::color_picker_hsva_2d(ui, &mut hsv, egui::color_picker::Alpha::OnlyBlend)
    {
        m.base_color = egui::Rgba::from(hsv).to_rgba_unmultiplied();
    }
    ui.horizontal(|ui| {
        ui.label(tr("HEX"));
        let c = egui::Color32::from(egui::Rgba::from_rgba_unmultiplied(
            m.base_color[0],
            m.base_color[1],
            m.base_color[2],
            m.base_color[3],
        ));
        let mut hex = format!("#{:02X}{:02X}{:02X}{:02X}", c.r(), c.g(), c.b(), c.a());
        // Preserve a partial edit across frames using egui's text-edit state.
        let key = ui.scope_id().with(("hex", id));
        let focused = ui.memory(|mem| mem.has_focus(key));
        if focused {
            hex = ui.data_mut(|d| d.get_temp::<String>(key)).unwrap_or(hex);
        }
        let response = ui.add(
            egui::TextEdit::singleline(&mut hex)
                .id(key)
                .desired_width(130.),
        );
        ui.data_mut(|d| d.insert_temp(key, hex.clone()));
        if response.changed() {
            if let Some(c) = parse_hex(&hex) {
                m.base_color = c;
            }
        }
    });
    let mut key_prop = None;
    let frame = app.frame.round();
    let key_tip = tr("Insert a keyframe for this property on the current frame");
    for (label, value, min, max, step, prop) in [
        (tr("Metallic"), &mut m.metallic, 0.0, 1.0, 0.01, "metallic"),
        (tr("Roughness"), &mut m.roughness, 0.0, 1.0, 0.01, "roughness"),
        (tr("Emission"), &mut m.emission, 0.0, 20.0, 0.1, "emission"),
    ] {
        let slot = app
            .scene
            .get(id)
            .map(|o| crate::panels::key_slot(o, &[prop], frame));
        ui.push_id(prop, |ui| {
            if crate::ui::primitives::prop_row(ui, slot, key_tip, |ui, w| {
                crate::ui::scrub::elastic_scrub_w(ui, ("mated", id, prop), label, value, min, max, step, "", false, Some(w));
            }) {
                key_prop = Some(prop);
            }
        });
    }
    if let Some(prop) = key_prop {
        app.scene.get_mut(id).unwrap().material = m.clone();
        app.key_property(id, &[prop]);
    }
    opacity_ui(app, ui, id);
    crate::ui::primitives::toggle_row(ui, tr("Pure emission"), &mut m.pure_emission);
    ui.horizontal(|ui| {
        ui.add_enabled(!m.normal_tex.empty(), egui::Slider::new(&mut m.bump, 0.0..=4.0).text(tr("Normal map strength")))
            .on_hover_text(tr("0 = flat, 1 = as painted, more = stronger relief. Needs a normal map."));
        ui.add_enabled_ui((m.bump - 1.0).abs() > 1e-4, |ui| {
            if crate::ui::primitives::icon_button(ui, Some(crate::ui::icons::Icon::Reset), "", false, egui::Vec2::splat(28.0))
                .on_hover_text(tr("Reset to 1"))
                .clicked()
            {
                m.bump = 1.0;
            }
        });
    });
    crate::ui_surface::controls(app, ui, m);
    crate::ui::primitives::hairline_sep(ui);
    ui.label(tr("Texture coordinates"));
    for (i, label) in [
        tr("Repeat X"),
        tr("Repeat Y"),
        tr("Offset X"),
        tr("Offset Y"),
    ]
    .into_iter()
    .enumerate()
    {
        ui.push_id(i, |ui| {
            let prop_name = format!("uv.{i}");
            let slot = app
                .scene
                .get(id)
                .map(|o| crate::panels::key_slot(o, &[prop_name.as_str()], frame));
            let (min, max, step) = if i < 2 { (0.1, 20.0, 0.1) } else { (-1.0, 1.0, 0.02) };
            if crate::ui::primitives::prop_row(ui, slot, key_tip, |ui, w| {
                crate::ui::scrub::elastic_scrub_w(ui, ("uv_xform", id, i), label, &mut m.uv_transform[i], min, max, step, "", false, Some(w));
            }) {
                app.scene.get_mut(id).unwrap().material = m.clone();
                app.key_property(id, &[&prop_name]);
            }
        });
    }
    crate::ui_uv::material_textures_ui(app, ui, m);
    crate::ui_surface::pbr_maps(app, ui, m);
    if ui.button(tr("Flip normal green channel")).clicked() {
        let base = app.file.as_ref().and_then(|p| p.parent());
        if let Some(im) = app.tex_cache.get_normal(&m.normal_tex, base) {
            let mut rgba = im.rgba.clone();
            for p in rgba.as_chunks_mut::<4>().0.iter_mut() {
                p[1] = 255 - p[1];
            }
            m.normal_tex = Default::default();
            m.normal_tex.embed_force(
                &pattern::encode_png_rgba(im.width, im.height, &rgba),
                "image/png",
            );
        }
    }
    ui.separator();
    ui.heading(tr("Procedural textures"));
    ui.horizontal_wrapped(|ui| {
        for k in PatternKind::ALL {
            ui.selectable_value(&mut app.material_editor.kind, k, tr(k.name()));
        }
    });
    ui.add(
        egui::Slider::new(&mut app.material_editor.scale, 2.0..=16.0)
            .step_by(2.0)
            .text(tr("Pattern repeats")),
    );
    ui.horizontal(|ui| {
        ui.label(tr("Two colors"));
        for c in &mut app.material_editor.colors {
            ui.color_edit_button_rgba_unmultiplied(c);
        }
    });
    ui.horizontal_wrapped(|ui| {
        for (slot, label) in [
            (0, tr("Use as texture")),
            (1, tr("Use as relief")),
            (2, tr("Use as emission")),
        ] {
            if ui.button(label).clicked() {
                let e = &app.material_editor;
                let (mask, rgba) =
                    pattern::generate_pattern(e.kind, e.scale, e.colors[0], e.colors[1], 256, 256);
                let rgba = if slot == 1 {
                    pattern::height_to_normal_map(&mask, 256, 256, 1.0, false)
                } else {
                    rgba
                };
                let tex = match slot {
                    0 => &mut m.base_tex,
                    1 => &mut m.normal_tex,
                    _ => {
                        m.emission = m.emission.max(1.0);
                        &mut m.emit_tex
                    }
                };
                *tex = Default::default();
                tex.embed_force(&pattern::encode_png_rgba(256, 256, &rgba), "image/png");
            }
        }
    });
    ui.separator();
    ui.heading(tr("My materials"));
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut app.material_editor.name)
                .hint_text(tr("Material name"))
                .desired_width(160.),
        );
        if ui
            .add_enabled(
                !app.material_editor.name.trim().is_empty(),
                egui::Button::new(tr("Save material")),
            )
            .clicked()
        {
            let mut saved = m.clone();
            let base = app.file.as_ref().and_then(|p| p.parent());
            let mut failed = false;
            for slot in [
                &mut saved.base_tex,
                &mut saved.normal_tex,
                &mut saved.emit_tex,
                &mut saved.rough_tex,
                &mut saved.metal_tex,
                &mut saved.ao_tex,
                &mut saved.height_tex,
            ] {
                if !slot.empty() {
                    if let Some((b, mime)) = crate::textures::TextureCache::raw_bytes(slot, base) {
                        slot.embed_force(&b, &mime);
                        slot.path.clear();
                    } else {
                        failed = true;
                    }
                }
            }
            if failed {
                app.toast(tr("Could not save material textures"));
            } else {
                let entry = SavedMaterial {
                    name: app.material_editor.name.trim().into(),
                    material: saved,
                };
                app.material_editor.library.materials.push(entry);
                persist(app);
            }
        }
    });
    let mut delete = None;
    for (i, entry) in app.material_editor.library.materials.iter().enumerate() {
        ui.push_id(("saved", i), |ui| {
            ui.horizontal(|ui| {
                if ui.button(&entry.name).clicked() { *m = entry.material.clone(); }
                if crate::ui::primitives::icon_button(ui, Some(crate::ui::icons::Icon::Close), "", false, egui::Vec2::splat(28.0))
                    .on_hover_text(tr("Delete material"))
                    .clicked()
                {
                    delete = Some(i);
                }
            });
        });
    }
    if let Some(i) = delete { app.material_editor.library.materials.remove(i); persist(app); }

}
fn persist(app: &mut App) {
    let result = library_path()
        .ok_or_else(|| tr("Material library unavailable").to_string())
        .and_then(|p| app.material_editor.library.save_to_path(&p));
    if let Err(e) = result {
        app.toast(&e);
    }
}
fn parse_hex(hex: &str) -> Option<[f32; 4]> {
    let h = hex.trim().trim_start_matches('#');
    if h.len() != 6 && h.len() != 8 {
        return None;
    }
    let n = u32::from_str_radix(h, 16).ok()?;
    let c = if h.len() == 6 {
        egui::Color32::from_rgb((n >> 16) as u8, (n >> 8) as u8, n as u8)
    } else {
        egui::Color32::from_rgba_unmultiplied(
            (n >> 24) as u8,
            (n >> 16) as u8,
            (n >> 8) as u8,
            n as u8,
        )
    };
    Some(egui::Rgba::from(c).to_rgba_unmultiplied())
}
fn preview(app: &mut App, ui: &mut egui::Ui, m: &Material) {
    use crate::render::*;
    ui.horizontal_wrapped(|ui| {
        for (i, label) in [tr("Sphere"), tr("Cube"), tr("Plane")]
            .into_iter()
            .enumerate()
        {
            if ui
                .selectable_value(&mut app.material_editor.shape, i, label)
                .changed()
            {
                let p = [Primitive::UvSphere, Primitive::Cube, Primitive::Plane][i];
                app.material_editor.preview_mesh = Arc::new(RenderMesh::build(&p.build()));
            }
        }
    });
    ui.checkbox(&mut app.material_editor.spin, tr("Rotate preview"));
    if app.material_editor.spin {
        app.material_editor.angle += ui.input(|i| i.stable_dt).min(0.1) * 0.45;
        ui.ctx().request_repaint();
    }
    let side = ui.available_width().min(240.);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(side, side), egui::Sense::hover());
    let eye = crate::camera::ViewCam {
        dist: 4.8,
        ..Default::default()
    }
    .eye(Vec2::ZERO, Vec2::splat(side));
    let base = app.file.as_ref().and_then(|p| p.parent());
    let desc = FrameDesc {
        view: eye.view,
        proj: eye.proj,
        cam_pos: eye.pos,
        items: vec![DrawItem {
            mesh: app.material_editor.preview_mesh.clone(),
            model: Mat4::from_rotation_z(app.material_editor.angle),
            color: m.base_color,
            cast_shadow: false,
            receive_shadow: false,
            metallic: m.metallic,
            roughness: m.roughness,
            emission: m.emission,
            toon: m.toon,
            toon_style: m.toon_style.clone(),
            pure_emission: m.pure_emission,
            uv_transform: m.uv_transform,
            bump: m.bump,
            base_tex: app.tex_cache.get(&m.base_tex, base),
            norm_tex: app.tex_cache.get_normal(&m.normal_tex, base),
            emit_tex: app.tex_cache.get(&m.emit_tex, base),
            surface: SurfaceDraw::of(m, &mut app.tex_cache, base, true),
            selected: 0,
            wire: None,
        }],
        quads: vec![],
        tint: vec![],
        batches: vec![],
        particles: vec![],
        lights: vec![GpuLight {
            pos: [-0.3, -0.5, 1., 0.],
            color: [2., 2., 2., 0.],
            dir: [0.; 3],
            ..Default::default()
        }],
        panorama: None,
        lighting: Default::default(),
        shadow_light: None,
        ambient: [0.25; 3],
        background: [0.055, 0.065, 0.08, 1.],
        shading: Shading::Material,
        xray: false,
        grid: false,
        outline: false,
        outline_width: 1.6,
        grid_scale: 1.,
        post: None,
        wire_on_top: false,
        face_orient: false,
        matcap: 0,
        cull: false,
        lod_budget: 0,
    };
    let renderer = app.renderer.clone();
    ui.painter().add(egui::PaintCallback {
        rect,
        callback: Arc::new(egui_glow::CallbackFn::new(move |info, painter| {
            let mut renderer = renderer.lock().unwrap();
            if let Some(r) = renderer.as_mut() {
                let vp = info.viewport_in_pixels();
                r.paint(
                    painter.gl(),
                    &desc,
                    [vp.width_px as f32, vp.height_px as f32],
                    crate::render::PaintOpts { scale: 1.0, dest: [vp.left_px, vp.from_bottom_px, vp.width_px, vp.height_px], trim: false, measure: false, smooth: false },
                );
            }
        })),
    });
}

pub fn toon_controls(ui: &mut egui::Ui, m: &mut Material) {
    use crate::ui::primitives::{disclosure, segmented_bar_full, toggle_row};
    use crate::ui::scrub::elastic_scrub;
    use crate::ui::tokens::{self, space};
    disclosure(ui, "artistic_shading", tr("Artistic shading"), true, None, |ui| {
        let tok = tokens::of(ui);
        let mut style_idx = (m.toon_style.style as usize).min(3);
        let style_labels = [tr("Legacy"), tr("Cartoon"), tr("Anime"), tr("Poster")];
        if segmented_bar_full(ui, "toon_style_tabs", &style_labels, &mut style_idx, tokens::row_height(ui)) {
            m.toon_style = atlas_core::scene::ToonStyle::preset(style_idx as u8);
        }
        ui.add_space(space::XS);
        let t = &mut m.toon_style;
        let mut bands = t.bands as f32;
        if elastic_scrub(ui, "toon_bands", tr("Cartoon bands"), &mut bands, 2.0, 8.0, 1.0, "", false).changed() {
            t.bands = bands.round().clamp(2.0, 8.0) as u8;
        }
        elastic_scrub(ui, "toon_thresh", tr("Shadow threshold"), &mut t.threshold, 0.0, 1.0, 0.01, "", false);
        elastic_scrub(ui, "toon_soft", tr("Shadow softness"), &mut t.softness, 0.0, 0.5, 0.01, "", false);
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(tr("Shadow color")).color(tok.ink_secondary));
            ui.color_edit_button_rgb(&mut t.shadow);
        });
        elastic_scrub(ui, "toon_rim", tr("Rim light"), &mut t.rim, 0.0, 2.0, 0.02, "", false);
        elastic_scrub(ui, "toon_spec", tr("Shaped highlight"), &mut t.specular, 0.0, 1.0, 0.01, "", false);
        elastic_scrub(ui, "toon_out", tr("Outline pixels"), &mut t.outline, 0.0, 8.0, 0.1, " px", false);
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(tr("Outline color")).color(tok.ink_secondary));
            ui.color_edit_button_rgb(&mut t.outline_color);
        });
        toggle_row(ui, tr("Silhouette only"), &mut t.silhouette);
    });
}
