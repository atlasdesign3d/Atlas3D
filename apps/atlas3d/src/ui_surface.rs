//! Material editor: realistic surface presets, layers (glass, subsurface,
//! clear coat, sheen, specular, anisotropy) and the extra PBR maps.
use crate::{app::App, tr};
use atlas_core::{scene::Material, surface::Preset};
use eframe::egui;

/// A slider with a tooltip; true when the value changed.
fn slider(ui: &mut egui::Ui, v: &mut f32, range: std::ops::RangeInclusive<f32>, label: &str, tip: &str) -> bool {
    ui.add(egui::Slider::new(v, range).text(label)).on_hover_text(tip).changed()
}

fn color(ui: &mut egui::Ui, c: &mut [f32; 3], label: &str, tip: &str) {
    ui.horizontal(|ui| {
        ui.color_edit_button_rgb(c).on_hover_text(tip);
        ui.label(label);
    });
}

/// One-click looks. Big buttons so a finger can hit them.
fn presets(app: &mut App, ui: &mut egui::Ui, m: &mut Material) {
    ui.label(egui::RichText::new(tr("One-click looks")).strong());
    ui.horizontal_wrapped(|ui| {
        for p in Preset::ALL {
            let tip = match p {
                Preset::Glass => tr("Clear glass: see-through with reflections"),
                Preset::Water => tr("Water: bluish, see-through"),
                Preset::Skin => tr("Skin: soft light bleeding into the shadows"),
                Preset::Wax => tr("Wax: warm, translucent"),
                Preset::Jade => tr("Jade: green stone with a polished layer"),
                Preset::BrushedMetal => tr("Brushed metal: highlights stretched in one direction"),
                Preset::CarPaint => tr("Car paint: colored base with a glossy varnish"),
                Preset::Velvet => tr("Velvet: fuzzy light on the edges"),
            };
            let b = egui::Button::new(tr(p.name())).min_size(egui::vec2(96.0, 32.0));
            if ui.add(b).on_hover_text(tip).clicked() {
                p.apply(m);
                if p == Preset::Glass || p == Preset::Water {
                    app.toast(tr("Tip: turn on Sky lighting in Render → Look for richer reflections"));
                }
            }
        }
    });
}

fn layer(ui: &mut egui::Ui, title: String, active: bool, body: impl FnOnce(&mut egui::Ui)) {
    let head = egui::RichText::new(if active { format!("● {title}") } else { title });
    egui::CollapsingHeader::new(head).default_open(active).show(ui, body);
}

pub fn controls(app: &mut App, ui: &mut egui::Ui, m: &mut Material) {
    ui.separator();
    ui.heading(tr("Realistic surface"));
    ui.label(egui::RichText::new(tr("Layers cost nothing until you use them. Best seen in Material Preview.")).weak().small());
    presets(app, ui, m);
    let fx = m.surface.fx_mask();
    use atlas_core::surface::fx;
    let s = &mut m.surface;
    layer(ui, tr("Glass").to_string(), fx & fx::TRANSMISSION != 0, |ui| {
        slider(ui, &mut s.transmission, 0.0..=1.0, &tr("Transmission"), &tr("How see-through the surface is"));
        slider(ui, &mut s.ior, 1.0..=2.5, &tr("IOR"), &tr("Index of refraction: water 1.33, glass 1.5, diamond 2.4"));
        color(ui, &mut s.glass_tint, &tr("Glass tint"), &tr("Color of the glass"));
        ui.label(egui::RichText::new(tr("Roughness above frosts the glass.")).weak().small());
    });
    layer(ui, tr("Subsurface").to_string(), fx & fx::SUBSURFACE != 0, |ui| {
        slider(ui, &mut s.subsurface, 0.0..=1.0, &tr("Subsurface"), &tr("Light scattering inside skin, wax or jade"));
        slider(ui, &mut s.subsurface_radius, 0.0..=1.0, &tr("Scatter radius"), &tr("How far light bleeds into the shadow side"));
        color(ui, &mut s.subsurface_color, &tr("Scatter color"), &tr("Color of the light that bleeds through"));
    });
    layer(ui, tr("Clear coat").to_string(), fx & fx::CLEARCOAT != 0, |ui| {
        slider(ui, &mut s.clearcoat, 0.0..=1.0, &tr("Clear coat"), &tr("Glossy varnish layer on top (car paint)"));
        slider(ui, &mut s.clearcoat_roughness, 0.0..=1.0, &tr("Coat roughness"), &tr("0 = mirror varnish"));
    });
    layer(ui, tr("Sheen").to_string(), fx & fx::SHEEN != 0, |ui| {
        slider(ui, &mut s.sheen, 0.0..=1.0, &tr("Sheen"), &tr("Fuzzy light on the edges of cloth and velvet"));
        slider(ui, &mut s.sheen_tint, 0.0..=1.0, &tr("Sheen tint"), &tr("0 = white sheen, 1 = base color"));
    });
    layer(ui, tr("Specular").to_string(), (s.specular - 0.5).abs() > 0.01 || s.specular_tint > 0.01, |ui| {
        slider(ui, &mut s.specular, 0.0..=1.0, &tr("Specular level"), &tr("Strength of highlights on non-metals (0.5 is neutral)"));
        slider(ui, &mut s.specular_tint, 0.0..=1.0, &tr("Specular tint"), &tr("0 = white highlights, 1 = base color"));
    });
    layer(ui, tr("Anisotropy").to_string(), fx & fx::ANISOTROPY != 0, |ui| {
        slider(ui, &mut s.anisotropy, -1.0..=1.0, &tr("Anisotropy"), &tr("Stretches highlights along the surface (brushed metal)"));
        slider(ui, &mut s.aniso_rotation, 0.0..=1.0, &tr("Direction"), &tr("Turns the brush direction (one full turn = 1)"));
    });
    if ui.add_enabled(!s.is_default(), egui::Button::new(tr("Reset realistic surface"))).clicked() {
        *s = Default::default();
    }
}

/// Roughness, metal, occlusion and height maps (grayscale images).
pub fn pbr_maps(app: &mut App, ui: &mut egui::Ui, m: &mut Material) {
    ui.separator();
    ui.label(egui::RichText::new(tr("PBR maps")).strong());
    ui.label(egui::RichText::new(tr("Grayscale images: white = full value.")).weak().small());
    let base_dir = app.file.as_ref().and_then(|p| p.parent().map(|p| p.to_path_buf()));
    let slots = [(&mut m.rough_tex, "rough"), (&mut m.metal_tex, "metal"), (&mut m.ao_tex, "ao"), (&mut m.height_tex, "height")];
    for (slot, tag) in slots {
        let (name, tip) = match tag {
            "rough" => (tr("Roughness map"), tr("Multiplies the roughness")),
            "metal" => (tr("Metal map"), tr("Multiplies the metallic value")),
            "ao" => (tr("Occlusion map"), tr("Darkens crevices in ambient light")),
            _ => (tr("Height map"), tr("Shifts the texture with the view angle (simple parallax)")),
        };
        ui.horizontal(|ui| {
            ui.label(name);
            if slot.empty() {
                if ui.button(tr("Choose image…")).on_hover_text(tip).clicked() {
                    #[cfg(not(target_os = "android"))]
                    crate::textures::TextureCache::pick_file(slot);
                    #[cfg(target_os = "android")]
                    if let Some(id) = app.active() {
                        crate::file_dialog::request_texture(app, id, tag);
                    }
                }
            } else {
                if let Some(im) = app.tex_cache.get(slot, base_dir.as_deref()) {
                    if app.tex_handles.len() > 64 {
                        app.tex_handles.clear();
                    }
                    let key = format!("thumb{tag}{}", slot.key());
                    let handle = app.tex_handles.entry(key).or_insert_with(|| {
                        let c = egui::ColorImage::from_rgba_unmultiplied([im.width as usize, im.height as usize], &im.rgba);
                        ui.ctx().load_texture("tex_thumb", c, egui::TextureOptions::LINEAR)
                    });
                    ui.image((handle.id(), egui::vec2(28.0, 28.0))).on_hover_text(tip);
                }
                ui.label(slot.display_name()).on_hover_text(slot.path.clone());
                if ui.small_button("🗑").on_hover_text(tr("Remove texture")).clicked() {
                    slot.clear();
                }
            }
        });
    }
    if !m.height_tex.empty() {
        slider(ui, &mut m.surface.height_scale, 0.0..=0.2, &tr("Height strength"), &tr("How strongly the height map shifts the surface"));
    }
    if !m.ao_tex.empty() {
        slider(ui, &mut m.surface.ao_strength, 0.0..=1.0, &tr("Occlusion strength"), &tr("How much the occlusion map darkens ambient light"));
    }
}

/// Developer check (`ATLAS_SETUP=realistic` / `realistic-before`): a row of
/// spheres with every look, on a checker floor, under a sky. The "before"
/// version keeps the same colors but only the old plain material values.
pub fn demo_scene(app: &mut App, effects: bool) {
    use atlas_core::{
        glam::Vec3,
        mesh::MeshRef,
        primitives::Primitive,
        scene::{ObjKind, Object},
    };
    app.scene = atlas_core::scene::Scene::startup();
    app.scene.objects.retain(|o| matches!(o.kind, ObjKind::Camera(_)));
    if let Some(c) = app.scene.objects.iter_mut().find(|o| matches!(o.kind, ObjKind::Camera(_))) {
        c.location = Vec3::new(0.0, -12.5, 6.0);
        c.rotation = Vec3::new(63.0, 0.0, 0.0);
    }
    let (_, rgba) = atlas_core::pattern::generate_pattern(atlas_core::pattern::PatternKind::Checks, 10.0, [0.16, 0.17, 0.2, 1.0], [0.72, 0.72, 0.7, 1.0], 256, 256);
    let mut floor = Object::new(0, "Floor", ObjKind::Mesh(MeshRef::new(Primitive::Plane.build())));
    floor.scale = Vec3::splat(9.0);
    floor.material.roughness = 0.6;
    floor.material.base_tex.embed_force(&atlas_core::pattern::encode_png_rgba(256, 256, &rgba), "image/png");
    app.scene.add(floor);
    let mut last = 0;
    let looks = [Preset::Glass, Preset::Water, Preset::Skin, Preset::Wax, Preset::Jade, Preset::BrushedMetal, Preset::CarPaint, Preset::Velvet];
    for (i, p) in looks.into_iter().enumerate() {
        let mut o = Object::new(0, p.name(), ObjKind::Mesh(MeshRef::new(Primitive::UvSphere.build())));
        o.location = Vec3::new((i % 4) as f32 * 2.4 - 3.6, if i < 4 { -1.5 } else { 1.5 }, 1.0);
        o.scale = Vec3::splat(1.0);
        if let ObjKind::Mesh(m) = &mut o.kind {
            m.make_mut().smooth = true;
        }
        p.apply(&mut o.material);
        if !effects {
            o.material.surface = Default::default();
        }
        last = app.scene.add(o);
    }
    app.select_only(last);
    let sun = Object::new(0, "Sun", ObjKind::Light(atlas_core::scene::Light { kind: atlas_core::scene::LightKind::Sun, color: [1.0; 3], power: 3.0, spot_angle: 45.0 }));
    let mut sun = sun;
    sun.rotation = Vec3::new(50.0, 0.0, 30.0);
    app.scene.add(sun);
    let look = &mut app.scene.look;
    look.environment = true;
    look.horizon = [0.55, 0.65, 0.8];
    look.zenith = [0.12, 0.28, 0.6];
    look.environment_strength = 1.0;
    look.shadows = true;
    app.shading = crate::render::Shading::Material;
    app.view.target = Vec3::new(0.0, 0.0, 0.8);
    app.view.dist = 13.0;
    app.view.yaw = -25.0;
    app.view.pitch = 24.0;
    app.ui_state.welcome = false;
}
