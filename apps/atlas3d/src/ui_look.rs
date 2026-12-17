//! Look (post-processing) for the user: one-click Looks, the "Look"
//! section of the Render properties, camera depth of field, and the
//! per-frame settings handed to the renderer (`postfx.rs`).

use crate::app::{App, PropsTab};
use crate::postfx::{DofDesc, PostDesc};
use crate::render::Shading;
use crate::tr;
use atlas_core::glam::Vec3;
use atlas_core::look::{Look, LookPreset, NamedLook, Quality, Tonemap};
use atlas_core::scene::{Camera, ObjId, ObjKind};
use eframe::egui::{self, RichText};

/// Icon of the Looks button and section.
pub const ICON: &str = "🎨";

impl App {
    /// Post settings for this frame (`None` = draw without post-processing).
    pub fn post_desc(&self, eye: &crate::camera::Eye, for_render: bool) -> Option<PostDesc> {
        let mut look = self.scene.effective_look();
        if !look.enabled || (!for_render && self.shading != Shading::Material) {
            return None;
        }
        let perf = self.perf();
        let quality = if for_render { Quality::High } else { perf.view_quality(self.prefs.render_quality) };
        if !for_render {
            perf.limit_look(&mut look);
        }
        Some(PostDesc {
            look: look.budgeted(!for_render && quality == Quality::Low),
            quality,
            // Never jagged edges in the view, even on the lightest quality.
            msaa: if for_render { quality.msaa() } else { quality.msaa().max(2) },
            post_scale: if for_render { 1.0 } else { perf.view_post_scale(self.prefs.post_scale) },
            world: self.scene.world.color,
            transparent: for_render && self.scene.render.transparent,
            time: (self.frame - 1.0) / self.scene.fps.max(1) as f32,
            dof: self.dof_desc(eye, for_render).filter(|_| for_render || perf.realistic_fx),
            px_scale: 1.0,
            motion: None,
        })
    }

    /// Where the camera and the objects were one frame earlier, for motion
    /// blur. `owners[i]` is the object that `items[i]` belongs to. Shown in
    /// renders, while playing and in camera view (a still free view has
    /// nothing to blur).
    pub fn motion_desc(&self, eye: &crate::camera::Eye, for_render: bool, items: &[crate::render::DrawItem], owners: &[ObjId]) -> Option<crate::postfx::MotionDesc> {
        let look = self.scene.effective_look();
        if !look.enabled || !look.lens.motion_blur || look.lens.shutter() <= 0.0 || (!for_render && !self.perf().realistic_fx) {
            return None;
        }
        if !for_render && !(self.playing || self.camera_view) {
            return None;
        }
        let prev = self.scene.sample_animation(self.frame - 1.0);
        let prev_view = match self.scene.active_camera.filter(|_| for_render || self.camera_view) {
            Some(cam) => {
                let (_, r, t) = prev.world_matrix(cam).to_scale_rotation_translation();
                atlas_core::glam::Mat4::from_rotation_translation(r, t).inverse()
            }
            None => eye.view,
        };
        let prev_models = items
            .iter()
            .zip(owners)
            .map(|(it, &id)| {
                let (now, before) = (self.scene.world_matrix(id), prev.world_matrix(id));
                let det = now.determinant();
                if prev.get(id).is_some() && det.is_finite() && det.abs() > 1e-12 {
                    before * now.inverse() * it.model
                } else {
                    it.model
                }
            })
            .collect();
        Some(crate::postfx::MotionDesc { prev_vp: eye.proj * prev_view, prev_models })
    }

    /// Depth of field of the active camera: in renders and when looking
    /// through the camera (like Blender).
    fn dof_desc(&self, eye: &crate::camera::Eye, for_render: bool) -> Option<DofDesc> {
        if !for_render && !self.camera_view {
            return None;
        }
        let cam_id = self.scene.active_camera?;
        let ObjKind::Camera(c) = &self.scene.get(cam_id)?.kind else { return None };
        let bg_only = !c.dof.enabled;
        // No camera blur: the "Blur background" switch of the Look still
        // blurs what is behind the subject (the focus point of the camera).
        let eff_look = self.scene.effective_look();
        let bg = &eff_look.bg_blur;
        if bg_only && !bg.is_on() {
            return None;
        }
        let focus = self.focus_distance(cam_id, c)?;
        let rf = self.scene.render_format();
        let (rw, rh) = (rf.width.max(1) as f32, rf.height.max(1) as f32);
        let mut k = if bg_only { bg.coc() } else { c.dof.coc_factor(c.fov_deg, focus) };
        // The camera angle may span the height (portrait or "Height" fit).
        let (tx, _) = atlas_core::cam_format::half_tans(c.fov_deg, rf.width, rf.height, rf.sensor_fit);
        k *= (c.fov_deg.to_radians() * 0.5).tan() / tx.max(1e-6);
        if !for_render {
            // In camera view the render frame is 90 % of the viewport (see viewport.rs).
            let (ra, size) = (rw / rh, eye.size);
            let (frame_w, _) = atlas_core::cam_format::frame_size_in_view(size.x, size.y.max(1.0), ra, 0.9);
            k *= frame_w / size.x.max(1.0);
        }
        Some(DofDesc { focus, coc: k, bg_only })
    }

    /// Distance from camera `cam_id` to its sharp plane.
    pub fn focus_distance(&self, cam_id: ObjId, c: &Camera) -> Option<f32> {
        let m = self.scene.world_matrix(cam_id);
        let pos = m.w_axis.truncate();
        let fwd = -m.z_axis.truncate().normalize_or(Vec3::Z);
        let target = c.dof.focus_object.filter(|&id| id != cam_id && self.scene.get(id).is_some());
        Some(match target {
            Some(id) => (self.scene.world_matrix(id).w_axis.truncate() - pos).dot(fwd).max(0.05),
            None => c.dof.focus_distance.max(0.05),
        })
    }

    /// Sun height (degrees) of the first sun light, or 40° without one.
    pub fn sun_elevation(&self) -> f32 {
        use atlas_core::scene::LightKind;
        self.scene
            .objects
            .iter()
            .find(|o| matches!(&o.kind, ObjKind::Light(l) if l.kind == LightKind::Sun))
            .map(|o| self.scene.world_matrix(o.id).z_axis.truncate().normalize_or_zero().z.clamp(-1.0, 1.0).asin().to_degrees())
            .unwrap_or(40.0)
    }

    /// Realism audit: fix one finding, or all of them (`None`).
    pub fn fix_realism(&mut self, only: Option<atlas_core::realism::Issue>) {
        let el = self.sun_elevation();
        let n = match only {
            Some(i) => atlas_core::realism::fix(&mut self.scene, i, el),
            None => atlas_core::realism::fix_all(&mut self.scene, el),
        };
        if n == 0 {
            self.toast(tr("Nothing to fix: the scene already looks realistic"));
            return;
        }
        self.label("Realism");
        self.commit();
        self.show_look_in_viewport();
        self.toast(format!("{} {}", ICON, tr("Scene made more realistic")));
    }

    pub fn apply_look(&mut self, p: LookPreset) {
        // A preset changes the mood, not the chosen screen filter or background blur.
        let (screen, bg_blur) = (self.scene.look.screen.clone(), self.scene.look.bg_blur.clone());
        self.scene.look = p.look();
        if p == LookPreset::Realistic {
            let el = self.sun_elevation();
            self.scene.look = Look::realistic(el);
        }
        self.scene.look.screen = screen;
        self.scene.look.bg_blur = bg_blur;
        self.label("Look");
        self.commit();
        self.show_look_in_viewport();
        self.toast(format!("{} {}", ICON, tr(p.name())));
    }

    pub fn apply_user_look(&mut self, i: usize) {
        let Some(n) = self.prefs.user_looks.get(i).cloned() else { return };
        self.scene.look = Look { enabled: true, ..n.look };
        self.label("Look");
        self.commit();
        self.show_look_in_viewport();
        self.toast(format!("{} {}", ICON, n.name));
    }

    pub fn toggle_look(&mut self) {
        self.scene.look.enabled = !self.scene.look.enabled;
        self.label("Look");
        self.commit();
        if self.scene.look.enabled {
            self.show_look_in_viewport();
        }
    }

    /// Looks are drawn in Material Preview: switch to it so a click shows something.
    fn show_look_in_viewport(&mut self) {
        if self.shading != Shading::Material {
            self.shading = Shading::Material;
        }
    }

    /// Store the scene's look in the preferences under `name`.
    pub fn save_look(&mut self, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        let look = Look { enabled: true, ..self.scene.look.clone() };
        if let Some(n) = self.prefs.user_looks.iter_mut().find(|n| n.name == name) {
            n.look = look;
        } else {
            self.prefs.user_looks.push(NamedLook { name: name.to_string(), look });
        }
        self.toast(format!("{}: {name}", tr("Look saved")));
    }

    /// Make the active camera keep the selected object in focus.
    pub fn focus_on_selected(&mut self) {
        let (Some(cam), Some(target)) = (self.scene.active_camera, self.focus_target()) else { return };
        if let Some(ObjKind::Camera(c)) = self.scene.get_mut(cam).map(|o| &mut o.kind) {
            c.dof.enabled = true;
            c.dof.focus_object = Some(target);
        }
        self.label("Camera Focus");
        self.commit();
        let name = self.scene.get(target).map(|o| o.name.clone()).unwrap_or_default();
        self.toast(format!("{}: {name}", tr("Camera focus")));
    }

    /// The object "Focus on Selected" would use.
    pub fn focus_target(&self) -> Option<ObjId> {
        let cam = self.scene.active_camera?;
        self.active().filter(|&id| id != cam)
    }
}

fn big(app: &App) -> f32 {
    if app.prefs.touch {
        app.prefs.touch_button_size.min(44.0)
    } else {
        0.0
    }
}

/// The preset buttons (+ the user's saved looks), used by the header
/// popup and the Render properties.
pub fn looks_grid(app: &mut App, ui: &mut egui::Ui) -> bool {
    let current = LookPreset::matching(&app.scene.look).filter(|_| app.scene.look.enabled);
    let h = big(app);
    let mut clicked = false;
    ui.horizontal_wrapped(|ui| {
        for p in LookPreset::ALL {
            let b = egui::Button::selectable(current == Some(p), tr(p.name())).min_size(egui::vec2(h * 2.0, h));
            if ui.add(b).on_hover_text(tr(p.tip())).clicked() {
                crate::actions::Act::ApplyLook(p).run(app, ui.ctx());
                clicked = true;
            }
        }
    });
    if !app.prefs.user_looks.is_empty() {
        ui.label(RichText::new(tr("My Looks")).weak());
        let mut remove = None;
        ui.horizontal_wrapped(|ui| {
            for (i, n) in app.prefs.user_looks.clone().iter().enumerate() {
                let on = app.scene.look.enabled && Look { enabled: true, ..app.scene.look.clone() } == n.look;
                let r = ui.add(egui::Button::selectable(on, format!("★ {}", n.name)).min_size(egui::vec2(h * 2.0, h)));
                if r.clicked() {
                    app.apply_user_look(i);
                    clicked = true;
                }
                r.context_menu(|ui| {
                    if ui.button(format!("🗑 {}", tr("Delete"))).clicked() {
                        remove = Some(i);
                        ui.close();
                    }
                });
                if ui.small_button("×").on_hover_text(tr("Delete")).clicked() {
                    remove = Some(i);
                }
            }
        });
        if let Some(i) = remove {
            app.prefs.user_looks.remove(i);
        }
    }
    clicked
}

/// Self-check only: scroll the Render tab to the screen filters once.
static SCROLL_TO_FILTER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Self-check only: scroll the Render tab to the realism check once.
static SCROLL_TO_CHECK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// "Realism check": what still looks artificial, with a fix for each.
pub fn realism_check(app: &mut App, ui: &mut egui::Ui) {
    if SCROLL_TO_CHECK.swap(false, std::sync::atomic::Ordering::Relaxed) {
        ui.scroll_to_cursor(Some(egui::Align::TOP));
    }
    let issues = atlas_core::realism::audit(&app.scene);
    let h = big(app);
    let badge = if issues.is_empty() {
        None
    } else {
        Some(issues.len().to_string())
    };
    crate::ui::primitives::disclosure(
        ui,
        "realism_check_v3",
        tr("Realism check"),
        false,
        badge.as_deref(),
        |ui| {
            if issues.is_empty() {
                ui.label(RichText::new(tr("Nothing looks artificial.")).weak());
                return;
            }
            let mut one = None;
            for i in &issues {
                ui.horizontal_wrapped(|ui| {
                    if ui.add(egui::Button::new(tr("Fix")).min_size(egui::vec2(h * 1.4, h))).clicked() {
                        one = Some(*i);
                    }
                    ui.label(tr(i.text()));
                });
            }
            if let Some(i) = one {
                app.fix_realism(Some(i));
            }
            crate::panels::act_button(ui, app, crate::actions::Act::FixRealism, false);
        },
    );
}

/// Open the Render tab with the Look settings.
pub fn open_settings(app: &mut App) {
    app.ui_state.props_tab = PropsTab::Render;
    app.prefs.show_sidebar = true;
}

fn effect_row(ui: &mut egui::Ui, on: &mut bool, name: &str, tip: &str, body: impl FnOnce(&mut egui::Ui)) {
    ui.checkbox(on, RichText::new(tr(name)).strong()).on_hover_text(tr(tip));
    if *on {
        ui.indent(name, |ui| {
            egui::Grid::new(("look", name)).num_columns(2).spacing([8.0, 4.0]).show(ui, body);
        });
    }
}

fn slider(ui: &mut egui::Ui, label: &str, v: &mut f32, r: std::ops::RangeInclusive<f32>) {
    ui.label(tr(label));
    ui.add(egui::Slider::new(v, r));
    ui.end_row();
}

/// "Screen filter": one button per filter, then its sliders.
fn screen_filter_ui(ui: &mut egui::Ui, f: &mut atlas_core::screen_fx::ScreenFilter, h: f32) {
    use atlas_core::screen_fx::{FilterKind, ScreenFilter};
    ui.add_space(4.0);
    let head = ui.label(RichText::new(tr("Screen filter")).strong());
    if SCROLL_TO_FILTER.swap(false, std::sync::atomic::Ordering::Relaxed) {
        head.scroll_to_me(Some(egui::Align::TOP));
    }
    ui.horizontal_wrapped(|ui| {
        for k in FilterKind::ALL {
            let b = egui::Button::selectable(f.kind == k, tr(k.name())).min_size(egui::vec2(h * 1.5, h));
            if ui.add(b).on_hover_text(tr(k.tip())).clicked() && f.kind != k {
                f.kind = k;
                if let Some((_, _, def)) = ScreenFilter::size_range(k) {
                    f.size = def;
                }
            }
        }
    });
    if f.kind == FilterKind::None {
        return;
    }
    egui::Grid::new("screen_filter").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
        slider(ui, "Amount", &mut f.amount, 0.0..=1.0);
        if let Some((lo, hi, _)) = ScreenFilter::size_range(f.kind) {
            let (label, suffix) = match f.kind {
                FilterKind::Posterize => ("Tones", ""),
                FilterKind::Pixelate => ("Pixels across", ""),
                _ => ("Lines", ""),
            };
            ui.label(tr(label));
            ui.add(egui::Slider::new(&mut f.size, lo..=hi).integer().suffix(suffix));
            ui.end_row();
        }
        if f.kind == FilterKind::Duotone {
            ui.label(tr("Shadows"));
            ui.color_edit_button_rgb(&mut f.shadow);
            ui.end_row();
            ui.label(tr("Highlights"));
            ui.color_edit_button_rgb(&mut f.highlight);
            ui.end_row();
        }
    });
}

/// Render -> "Look & Sky" sub-tab: 1-click Studio Lighting presets, Float HDRI
/// sky loader, Scene Look FX Rack, and compact Look presets.
pub fn look_sky_tab(app: &mut App, ui: &mut egui::Ui) {
    use crate::app::StudioLightPreset;
    use crate::ui::icons::Icon;
    use crate::ui::primitives::{hairline_sep, secondary_button, toggle_row};
    use crate::ui::scrub::elastic_scrub;
    use crate::ui::tokens::{self, space, type_scale};

    let t = tokens::of(ui);
    let row_h = tokens::row_height(ui);

    // 1-Click Studio Lighting Presets
    ui.label(
        RichText::new(tr("Studio Lighting"))
            .font(tokens::font_semibold(type_scale::TITLE))
            .color(t.ink_primary),
    );
    ui.add_space(space::XS);
    ui.horizontal_wrapped(|ui| {
        for preset in StudioLightPreset::ALL {
            if secondary_button(ui, Some(Icon::Light), tr(preset.name()), egui::Vec2::new(0.0, row_h)).clicked() {
                app.apply_studio_lighting(preset);
            }
        }
    });

    hairline_sep(ui);

    // Float HDRI / 360 Panorama Sky
    let base_dir = app.file.as_ref().and_then(|p| p.parent().map(|p| p.to_path_buf()));
    let has_pano = !app.scene.look.panorama.empty();
    let is_hdr16 = has_pano
        && app
            .tex_cache
            .get(&app.scene.look.panorama, base_dir.as_deref())
            .is_some_and(|im| im.is_hdr_float());

    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(tr("HDRI Sky"))
                .font(tokens::font_semibold(type_scale::TITLE))
                .color(t.ink_primary),
        );
        if is_hdr16 {
            ui.label(
                RichText::new("RGBA16F HDR")
                    .font(egui::FontId::monospace(type_scale::META))
                    .color(t.accent),
            );
        }
    });
    ui.add_space(space::XS);
    ui.horizontal_wrapped(|ui| {
        if secondary_button(ui, Some(Icon::FolderPlus), tr("Load HDRI / Sky..."), egui::Vec2::new(0.0, row_h))
            .on_hover_text(tr("Load a 360 .hdr, PNG or JPG environment map"))
            .clicked()
        {
            crate::actions::Act::LoadPanorama.run(app, ui.ctx());
        }
        if has_pano
            && secondary_button(ui, Some(Icon::Trash), tr("Remove panorama"), egui::Vec2::new(0.0, row_h)).clicked()
        {
            app.scene.look.panorama.clear();
            app.label("Look");
        }
    });
    let mut l_env = app.scene.look.clone();
    toggle_row(ui, tr("Sky lighting"), &mut l_env.environment);
    if l_env.environment || has_pano {
        elastic_scrub(ui, "sky_rot_quick", tr("Sky rotation"), &mut l_env.sky_rotation, 0.0, 360.0, 1.0, " deg", false);
        elastic_scrub(ui, "sky_str_quick", tr("Environment strength"), &mut l_env.environment_strength, 0.0, 3.0, 0.05, "", false);
    }
    if l_env != app.scene.look {
        app.scene.look = l_env;
        app.label("Look");
    }

    hairline_sep(ui);

    // Scene Look FX Rack
    crate::ui::fx_rack::scene_fx_rack(app, ui);

    hairline_sep(ui);

    // Compact Look Presets
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(tr("Look"))
                .font(tokens::font_semibold(type_scale::TITLE))
                .color(t.ink_primary),
        );
        let mut en = app.scene.look.enabled;
        if ui
            .checkbox(&mut en, tr("On"))
            .on_hover_text(tr("Post-processing for Material Preview and renders"))
            .changed()
        {
            app.toggle_look();
        }
    });
    if app.shading != Shading::Material {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(tr("Switch to Material Preview to see lighting and look effects.")).color(t.ink_muted).small());
            if ui.small_button(tr("Show")).clicked() {
                app.shading = Shading::Material;
            }
        });
    }
    looks_grid(app, ui);
    ui.add_space(space::XS);
    if secondary_button(ui, Some(Icon::Save), tr("Save Look"), egui::Vec2::new(0.0, row_h)).clicked() {
        crate::actions::Act::SaveLook.run(app, ui.ctx());
    }
}

/// Render -> "Advanced" sub-tab: Realtime lighting, Color/Lens/PostFX, Realism check,
/// and device quality all cleanly collapsed into disclosures.
pub fn look_advanced_tab(app: &mut App, ui: &mut egui::Ui) {
    use crate::ui::primitives::disclosure;

    let mut l = app.scene.look.clone();
    let rt_active = l.ssr || l.ssgi || l.contact_shadows || l.volumetric;
    let rt_badge = if rt_active { Some(tr("Active")) } else { None };
    disclosure(ui, "adv_rt_lighting", tr("Realtime lighting"), false, rt_badge, |ui| {
        egui::ComboBox::from_id_salt("lighting_quality").selected_text(tr(l.lighting_quality.name())).show_ui(ui, |ui| {
            for q in Quality::ALL { ui.selectable_value(&mut l.lighting_quality, q, tr(q.name())); }
        });
        ui.checkbox(&mut l.shadows, tr("Soft shadows"));
        let current = match l.shadow_light {
            None => tr("Automatic"),
            Some(id) => app.scene.get(id).map(|o| o.name.as_str()).unwrap_or(tr("Missing light")),
        };
        egui::ComboBox::from_id_salt("shadow_light").selected_text(current).show_ui(ui, |ui| {
            ui.selectable_value(&mut l.shadow_light, None, tr("Automatic"));
            for o in &app.scene.objects {
                if matches!(&o.kind, ObjKind::Light(light) if light.kind != atlas_core::scene::LightKind::Point) {
                    ui.selectable_value(&mut l.shadow_light, Some(o.id), &o.name);
                }
            }
        });
        slider(ui, "Shadow distance", &mut l.shadow_distance, 1.0..=200.0);
        slider(ui, "Shadow bias", &mut l.shadow_bias, 0.00001..=0.02);
        slider(ui, "Light size (soft penumbra)", &mut l.shadow_softness, 0.0..=10.0);
        ui.checkbox(&mut l.contact_shadows, tr("Contact shadows")).on_hover_text(tr("Short rays toward the light so objects sit on the floor"));
        if l.contact_shadows {
            slider(ui, "Contact length", &mut l.contact_length, 0.05..=2.0);
            slider(ui, "Contact strength", &mut l.contact_strength, 0.0..=1.0);
        }
        ui.checkbox(&mut l.ssr, tr("Screen reflections")).on_hover_text(tr("Shiny floors and objects reflect nearby things (heavier on phones)"));
        if l.ssr {
            slider(ui, "Reflection strength", &mut l.ssr_strength, 0.0..=1.0);
            slider(ui, "Reflection distance", &mut l.ssr_distance, 1.0..=60.0);
        }
        ui.checkbox(&mut l.ssgi, tr("Bounce light (GI)")).on_hover_text(tr("Nearby surfaces tint each other with their color"));
        if l.ssgi {
            slider(ui, "Bounce strength", &mut l.ssgi_strength, 0.0..=3.0);
            slider(ui, "Bounce radius", &mut l.ssgi_radius, 0.1..=6.0);
        }
        ui.checkbox(&mut l.volumetric, tr("Volumetric fog")).on_hover_text(tr("Fog lit by the shadow light: visible beams. Turn on Soft shadows for beams"));
        if l.volumetric {
            slider(ui, "Fog density", &mut l.volumetric_density, 0.0..=0.5);
            slider(ui, "Forward scatter", &mut l.volumetric_anisotropy, -0.9..=0.9);
            slider(ui, "Fog distance", &mut l.volumetric_distance, 5.0..=200.0);
        }
        ui.checkbox(&mut l.ao, tr("Ambient occlusion"));
        slider(ui, "Occlusion radius", &mut l.ao_radius, 0.01..=5.0);
        slider(ui, "Occlusion strength", &mut l.ao_strength, 0.0..=3.0);
        ui.checkbox(&mut l.shafts, tr("Light shafts"));
        slider(ui, "Shaft strength", &mut l.shaft_strength, 0.0..=2.0);
        ui.horizontal(|ui| { ui.label(tr("Horizon")); ui.color_edit_button_rgb(&mut l.horizon); });
        ui.horizontal(|ui| { ui.label(tr("Zenith")); ui.color_edit_button_rgb(&mut l.zenith); });
        ui.horizontal(|ui| { ui.label(tr("Sun color")); ui.color_edit_button_rgb(&mut l.sun_color); });
        slider(ui, "Sun size", &mut l.sun_size, 0.1..=20.0);
    });

    disclosure(ui, "adv_post_color", tr("Color, Lens & PostFX"), false, None, |ui| {
        ui.add_enabled_ui(l.enabled, |ui| {
            egui::Grid::new("look_color").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                ui.label(tr("Tone curve"));
                egui::ComboBox::from_id_salt("tonemap").selected_text(tr(l.tonemap.name())).show_ui(ui, |ui| {
                    for t in Tonemap::ALL {
                        ui.selectable_value(&mut l.tonemap, t, tr(t.name()));
                    }
                });
                ui.end_row();
                ui.label(tr("Exposure"));
                ui.add(egui::Slider::new(&mut l.exposure, -3.0..=3.0).suffix(" EV"));
                ui.end_row();
                slider(ui, "Contrast", &mut l.contrast, 0.5..=1.8);
                slider(ui, "Saturation", &mut l.saturation, 0.0..=2.0);
                slider(ui, "Warmth", &mut l.warmth, -1.0..=1.0);
                crate::ui_lens::color_rows(ui, &mut l);
            });
            crate::ui_lens::section(ui, &mut l, app.prefs.render_quality);
            effect_row(ui, &mut l.bloom, "Bloom", "Bright things glow", |ui| {
                slider(ui, "Intensity", &mut l.bloom_intensity, 0.0..=2.0);
                slider(ui, "Threshold", &mut l.bloom_threshold, 0.0..=4.0);
                slider(ui, "Radius", &mut l.bloom_radius, 0.0..=1.0);
            });
            if l.bloom {
                ui.indent("dirt", |ui| {
                    effect_row(ui, &mut l.lens_dirt, "Dirty lens", "Smudges on the lens light up with the glow", |ui| {
                        slider(ui, "Amount", &mut l.lens_dirt_amount, 0.0..=2.0);
                    });
                });
            }
            effect_row(ui, &mut l.fog, "Fog", "Haze that grows with distance (and can stay near the ground)", |ui| {
                slider(ui, "Density", &mut l.fog_density, 0.0..=0.5);
                ui.label(tr("Start"));
                ui.add(egui::DragValue::new(&mut l.fog_start).update_while_editing(false).speed(0.1).range(0.0..=1000.0).suffix(" m"));
                ui.end_row();
                slider(ui, "Ground fog", &mut l.fog_falloff, 0.0..=4.0);
                if l.fog_falloff > 0.0 {
                    ui.label(tr("Fog height"));
                    ui.add(egui::DragValue::new(&mut l.fog_height).update_while_editing(false).speed(0.05).range(-100.0..=100.0).suffix(" m"));
                    ui.end_row();
                }
                ui.label(tr("Color"));
                ui.horizontal(|ui| {
                    ui.checkbox(&mut l.fog_world_color, tr("World"));
                    if !l.fog_world_color {
                        ui.color_edit_button_rgb(&mut l.fog_color);
                    }
                });
                ui.end_row();
            });
            effect_row(ui, &mut l.vignette, "Vignette", "Darker corners", |ui| {
                slider(ui, "Amount", &mut l.vignette_amount, 0.0..=1.0);
                slider(ui, "Size", &mut l.vignette_size, 0.0..=1.0);
            });
            effect_row(ui, &mut l.rain, "Rain on the lens", "Water drops on the glass (animated with the timeline)", |ui| {
                slider(ui, "Amount", &mut l.rain_amount, 0.0..=1.0);
            });
            effect_row(ui, &mut l.grain, "Film grain", "Fine moving noise like film", |ui| {
                slider(ui, "Amount", &mut l.grain_amount, 0.0..=0.5);
            });
            effect_row(ui, &mut l.chroma, "Color fringes", "Subtle chromatic aberration at the edges", |ui| {
                slider(ui, "Amount", &mut l.chroma_amount, 0.0..=1.0);
            });
            let cam_dof = app.scene.active_camera.and_then(|c| app.scene.get(c)).is_some_and(|o| matches!(&o.kind, ObjKind::Camera(c) if c.dof.enabled));
            effect_row(ui, &mut l.bg_blur.enabled, "Blur background", "Blurs everything behind the subject, like a portrait photo (the camera focus marks the subject)", |ui| {
                slider(ui, "Amount", &mut l.bg_blur.amount, 0.0..=1.0);
            });
            if l.bg_blur.enabled {
                let t = if cam_dof { "The camera depth of field is on and takes priority." } else { "Sharp at the camera focus (Data tab of the camera). Seen in camera view and renders." };
                ui.label(RichText::new(tr(t)).weak());
            }
            screen_filter_ui(ui, &mut l.screen, big(app));
        });
    });

    if l != app.scene.look {
        app.scene.look = l;
        app.label("Look");
    }

    realism_check(app, ui);

    disclosure(ui, "adv_device_quality", tr("Viewport quality (this device)"), false, None, |ui| {
        quality_props(app, ui);
    });
}

/// Legacy wrapper kept for any callers expecting combined Look settings.
#[allow(dead_code)]
pub fn look_props(app: &mut App, ui: &mut egui::Ui) {
    look_sky_tab(app, ui);
    look_advanced_tab(app, ui);
}

/// Viewport quality (saved per device, not in the file).
pub fn quality_props(app: &mut App, ui: &mut egui::Ui) {
    ui.label(RichText::new(tr("Viewport quality (this device)")).strong());
    ui.horizontal(|ui| {
        for q in Quality::ALL {
            ui.selectable_value(&mut app.prefs.render_quality, q, tr(q.name()));
        }
    });
    let mut pct = app.prefs.post_scale * 100.0;
    if ui.add(egui::Slider::new(&mut pct, 25.0..=100.0).step_by(5.0).suffix(" %").text(tr("Effects resolution"))).changed() {
        app.prefs.post_scale = pct / 100.0;
    }
    ui.label(RichText::new(tr("Renders always use high quality.")).weak());
}

/// Depth of field rows for the camera Data tab.
pub fn camera_dof_props(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    let Some(ObjKind::Camera(c)) = app.scene.get(id).map(|o| o.kind.clone()) else { return };
    let mut d = c.dof.clone();
    ui.separator();
    ui.checkbox(&mut d.enabled, RichText::new(tr("Depth of field")).strong()).on_hover_text(tr("Blur what is nearer or farther than the focus"));
    if d.enabled {
        egui::Grid::new("dof").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
            ui.label(tr("Focus on object"));
            let name = d.focus_object.and_then(|o| app.scene.get(o)).map(|o| o.name.clone()).unwrap_or_else(|| tr("None").into());
            egui::ComboBox::from_id_salt("dof_obj").selected_text(name).show_ui(ui, |ui| {
                ui.selectable_value(&mut d.focus_object, None, tr("None"));
                for o in app.scene.objects.iter().filter(|o| o.id != id) {
                    ui.selectable_value(&mut d.focus_object, Some(o.id), &o.name);
                }
            });
            ui.end_row();
            if d.focus_object.is_none() {
                ui.label(tr("Focus distance"));
                ui.add(egui::DragValue::new(&mut d.focus_distance).update_while_editing(false).speed(0.05).range(0.05..=10000.0).suffix(" m"));
                ui.end_row();
            }
            ui.label(tr("Aperture"));
            ui.add(egui::Slider::new(&mut d.f_stop, 0.7..=22.0).logarithmic(true).prefix("f/")).on_hover_text(tr("Smaller number = blurrier background"));
            ui.end_row();
        });
        if app.focus_target().is_some() && app.scene.active_camera == Some(id) {
            crate::panels::act_button(ui, app, crate::actions::Act::FocusOnSelected, false);
        }
        if let Some(f) = app.focus_distance(id, &c) {
            ui.label(RichText::new(format!("{}: {f:.2} m", tr("Sharp at"))).weak());
        }
        if !app.camera_view {
            ui.label(RichText::new(tr("Seen in camera view (Numpad 0) with Material Preview, and in renders.")).weak());
        }
    }
    if d != c.dof {
        if let Some(ObjKind::Camera(cm)) = app.scene.get_mut(id).map(|o| &mut o.kind) {
            cm.dof = d;
        }
        app.label("Camera");
    }
}

/// "Save Look…" name dialog.
pub fn windows(app: &mut App, ctx: &egui::Context) {
    let id = egui::Id::unique("save_look_name");
    let Some(mut name) = ctx.data(|d| d.get_temp::<String>(id)) else { return };
    let mut open = true;
    let mut done = false;
    let win = egui::Window::new(tr("Save Look"))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO);
    crate::ui::shell::mobile_constrain_compact_dialog(ctx, win).show(ctx, |ui| {
            ui.label(tr("Name"));
            let r = ui.text_edit_singleline(&mut name);
            crate::ui::primitives::keep_focus(&r);
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.horizontal(|ui| {
                if ui.button(tr("Save")).clicked() || enter {
                    app.save_look(&name);
                    done = true;
                }
                if ui.button(tr("Cancel")).clicked() {
                    done = true;
                }
            });
        });
    ctx.data_mut(|d| {
        if open && !done {
            d.insert_temp(id, name);
        } else {
            d.remove::<String>(id);
        }
    });
}

/// Ask for a name, then save the current look (`Act::SaveLook`).
pub fn ask_save(app: &App, ctx: &egui::Context) {
    let n = app.prefs.user_looks.len() + 1;
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique("save_look_name"), format!("{} {n}", tr("My Look"))));
}

/// Self-check setups: `look-<preset>` (e.g. `look-dream`), `look-panel`,
/// `look-dof` (camera view with depth of field), `look-scene` (a few
/// objects and a bright light to show the effects).
pub fn selftest(app: &mut App, part: &str) {
    let rest = &part["look-".len()..];
    if let Some(p) = LookPreset::ALL.into_iter().find(|p| p.name().eq_ignore_ascii_case(rest)) {
        app.apply_look(p);
        return;
    }
    match rest {
        "off" => {
            app.scene.look.enabled = false;
        }
        "panel" => open_settings(app),
        "filters-ui" => {
            open_settings(app);
            SCROLL_TO_FILTER.store(true, std::sync::atomic::Ordering::Relaxed);
            app.scene.look.screen.kind = atlas_core::screen_fx::FilterKind::Duotone;
            app.scene.look.bg_blur.enabled = true;
        }
        "check" => {
            open_settings(app);
            SCROLL_TO_CHECK.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        "scene" => {
            use atlas_core::primitives::Primitive;
            app.shading = Shading::Material;
            for (i, (p, x, y, col, emit)) in [
                (Primitive::UvSphere, -3.0, 4.0, [0.9, 0.25, 0.15, 1.0], 0.0),
                (Primitive::Cylinder, 3.0, 8.0, [0.2, 0.5, 0.9, 1.0], 0.0),
                (Primitive::IcoSphere, 0.0, -2.5, [1.0, 0.85, 0.4, 1.0], 6.0),
                (Primitive::Cube, -6.0, 14.0, [0.3, 0.8, 0.35, 1.0], 0.0),
            ]
            .into_iter()
            .enumerate()
            {
                app.add_primitive(p);
                let id = app.active().unwrap();
                let o = app.scene.get_mut(id).unwrap();
                o.name = format!("LookTest{i}");
                o.location = Vec3::new(x, y, 1.0);
                o.material.base_color = col;
                o.material.emission = emit;
            }
            app.add_primitive(Primitive::Plane);
            let id = app.active().unwrap();
            let o = app.scene.get_mut(id).unwrap();
            o.scale = Vec3::new(30.0, 30.0, 1.0);
            o.location = Vec3::new(0.0, 0.0, -1.0);
            app.scene.world.color = [0.25, 0.3, 0.38];
        }
        // `look-filter-<kind>` (mono, sepia, invert, posterize, duotone, pixelate, scanlines).
        k if k.starts_with("filter-") => {
            use atlas_core::screen_fx::{FilterKind, ScreenFilter};
            let want = &k["filter-".len()..];
            if let Some(kind) = FilterKind::ALL.into_iter().find(|f| f.name().to_lowercase().starts_with(want)) {
                app.scene.look.screen.kind = kind;
                if let Some((_, _, d)) = ScreenFilter::size_range(kind) {
                    app.scene.look.screen.size = d;
                }
            }
            app.shading = Shading::Material;
        }
        // Blur only what is behind the subject; no camera DoF.
        "bgblur" => {
            app.scene.look.bg_blur = atlas_core::screen_fx::BackgroundBlur { enabled: true, amount: 1.0 };
            if let Some(cam) = app.scene.active_camera {
                let target = app.scene.objects.iter().find(|o| o.name == "LookTest2").map(|o| o.id);
                if let Some(ObjKind::Camera(c)) = app.scene.get_mut(cam).map(|o| &mut o.kind) {
                    c.dof.enabled = false;
                    c.dof.focus_object = target;
                }
                app.camera_view = true;
                app.shading = Shading::Material;
            }
        }
        "dof" => {
            if let Some(cam) = app.scene.active_camera {
                let target = app.scene.objects.iter().find(|o| o.name == "LookTest2").or_else(|| app.scene.objects.iter().find(|o| o.name == "Cube")).map(|o| o.id);
                if let Some(ObjKind::Camera(c)) = app.scene.get_mut(cam).map(|o| &mut o.kind) {
                    c.dof.enabled = true;
                    c.dof.f_stop = 1.4;
                    c.dof.focus_object = target;
                }
                app.camera_view = true;
                app.shading = Shading::Material;
            }
        }
        _ => {}
    }
}

/// `ATLAS_BENCH=<frames>`: after the setup, time `frames` viewport frames
/// (vsync is off in this mode), print the average and quit. Returns true
/// while it owns the self-check.
pub fn bench_step(app: &mut App, ctx: &egui::Context, frame: u64) -> bool {
    let Some(n) = std::env::var("ATLAS_BENCH").ok().and_then(|s| s.parse::<u64>().ok()) else { return false };
    if frame < 15 {
        return false;
    }
    let id = egui::Id::unique("bench_start");
    ctx.request_repaint();
    if std::env::var("ATLAS_SETUP").is_ok_and(|s| s.split(',').any(|p| p == "orbit")) {
        app.view.yaw += 1.5;
        app.mark_camera_moved();
    }
    if frame == 15 {
        ctx.data_mut(|d| d.insert_temp(id, std::time::Instant::now()));
    } else if frame == 15 + n {
        let t0 = ctx.data(|d| d.get_temp::<std::time::Instant>(id)).unwrap();
        let ms = t0.elapsed().as_secs_f64() * 1000.0 / n as f64;
        let setup = std::env::var("ATLAS_SETUP").unwrap_or_default();
        let rs = app.health.render_stats.lock().map(|s| *s).unwrap_or_default();
        eprintln!(
            "BENCH setup={setup} profile={:?} quality={:?} frames={n} avg_frame_ms={ms:.3} fps={:.1} tris={}/{} boxed={} culled={} shadow_maps={} prep_ms={:.2} paint_cpu_ms={:.2}",
            app.prefs.quality, app.prefs.render_quality, 1000.0 / ms, rs.tris, rs.scene_tris, rs.boxed, rs.culled, rs.shadow_draws, app.health.prep_ms, rs.cpu_ms
        );
        app.saved_marker();
        app.ui_state.allow_close = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
    true
}
