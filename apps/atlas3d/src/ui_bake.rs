//! Bake Textures window: ambient occlusion, normal maps and lit colour
//! written to an image on a worker thread, with progress and cancel. The
//! result is assigned to the active object's material and can be saved
//! as PNG.

use crate::app::App;
use crate::tr;
use atlas_core::bake::{self, BakeControl, BakeImage, BakeKind, BakeLight, BakeSettings};
use atlas_core::glam::{Mat4, Vec3};
use atlas_core::mesh::Mesh;
use atlas_core::scene::{LightKind, ObjId, ObjKind};
use eframe::egui::{self, RichText};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

struct Job {
    ctl: Arc<BakeControl>,
    rx: Receiver<Option<BakeImage>>,
    kind: BakeKind,
    target: ObjId,
}

pub struct BakeState {
    pub open: bool,
    pub settings: BakeSettings,
    /// Detailed object projected onto the active one (Normals).
    pub source: Option<ObjId>,
    job: Option<Job>,
    /// Last finished bake (kept for the preview and PNG export).
    last: Option<BakeImage>,
    last_kind: BakeKind,
    preview: Option<egui::TextureHandle>,
}

impl Default for BakeState {
    fn default() -> Self {
        Self {
            open: false,
            settings: BakeSettings::default(),
            source: None,
            job: None,
            last: None,
            last_kind: BakeKind::Ao,
            preview: None,
        }
    }
}

impl BakeState {
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }
}

pub fn kind_name(k: BakeKind) -> String {
    match k {
        BakeKind::Ao => tr("Ambient Occlusion"),
        BakeKind::Normals => tr("Normals"),
        BakeKind::Lit => tr("Color + Lighting"),
    }
    .to_string()
}

fn mesh_in_space(m: &Mesh, to: Mat4) -> Mesh {
    let mut out = m.clone();
    for v in &mut out.verts {
        *v = to.transform_point3(*v);
    }
    out
}

/// Open the window (and pick a sensible detail source: another selected mesh).
pub fn open(app: &mut App) {
    app.bake.open = true;
    let act = app.active();
    if app.bake.source.is_none() {
        app.bake.source = app
            .selection
            .iter()
            .copied()
            .find(|&i| Some(i) != act && app.scene.get(i).is_some_and(|o| o.mesh().is_some()));
    }
}

/// Start baking the active object. Unwraps it first when it has no UVs.
pub fn start(app: &mut App) {
    if app.bake.job.is_some() {
        return;
    }
    let Some(target) = app.active().filter(|&i| app.scene.get(i).is_some_and(|o| o.mesh().is_some())) else {
        app.toast(tr("Select a mesh object to bake"));
        return;
    };
    // No UVs yet: unwrap automatically (undoable).
    let needs_uv = app.scene.get(target).and_then(|o| o.mesh()).is_some_and(|m| !m.has_uvs());
    if needs_uv {
        if let Some(m) = app.scene.get_mut(target).and_then(|o| o.mesh_mut()) {
            bake::ensure_uvs(m);
        }
        app.label("Bake: Auto UV Unwrap");
        app.toast(tr("No UVs found: unwrapped automatically"));
    }
    let Some((tmesh, _)) = app.eval(target) else { return };
    if !tmesh.has_uvs() {
        app.toast(tr("This object has no usable UVs (check its modifiers)"));
        return;
    }
    let world = app.scene.world_matrix(target);
    let inv = world.inverse();
    let kind = app.bake.settings.kind;

    let mut source = None;
    if kind == BakeKind::Normals {
        let src = app.bake.source.filter(|&s| s != target && app.scene.get(s).is_some_and(|o| o.mesh().is_some()));
        match src {
            Some(s) => {
                let sw = app.scene.world_matrix(s);
                if let Some((sm, _)) = app.eval(s) {
                    source = Some(mesh_in_space(&sm, inv * sw));
                }
            }
            None => {
                app.toast(tr("Choose the detailed object to copy normals from"));
                return;
            }
        }
    }

    let mut settings = app.bake.settings.clone();
    if let Some(o) = app.scene.get(target) {
        settings.base_color = [o.material.base_color[0], o.material.base_color[1], o.material.base_color[2]];
    }
    settings.lights = app
        .scene
        .objects
        .iter()
        .filter(|o| o.visible)
        .filter_map(|o| {
            let ObjKind::Light(l) = &o.kind else { return None };
            let w = app.scene.world_matrix(o.id);
            let col = Vec3::from(l.color);
            Some(match l.kind {
                LightKind::Sun => BakeLight { vec: inv.transform_vector3(w.transform_vector3(Vec3::Z)).normalize_or(Vec3::Z), sun: true, color: col * l.power * 0.5 },
                _ => BakeLight { vec: inv.transform_point3(w.transform_point3(Vec3::ZERO)), sun: false, color: col * l.power * 0.02 },
            })
        })
        .collect();
    if kind == BakeKind::Lit && settings.lights.is_empty() {
        app.toast(tr("No lights in the scene: baking with ambient light only"));
    }

    let ctl = BakeControl::new();
    let (tx, rx) = channel();
    let c2 = ctl.clone();
    std::thread::spawn(move || {
        let _ = tx.send(bake::bake(&tmesh, source.as_ref(), &settings, &c2));
    });
    app.bake.job = Some(Job { ctl, rx, kind, target });
}

fn png_bytes(img: &BakeImage) -> Option<Vec<u8>> {
    let im = image::RgbaImage::from_raw(img.size, img.size, img.rgba.clone())?;
    let mut out = std::io::Cursor::new(Vec::new());
    im.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

/// Called every frame: collects a finished bake and assigns it to the material.
pub fn poll(app: &mut App, ctx: &egui::Context) {
    let Some(job) = &app.bake.job else { return };
    ctx.request_repaint();
    let Ok(res) = job.rx.try_recv() else { return };
    let (kind, target) = (job.kind, job.target);
    app.bake.job = None;
    let Some(img) = res else {
        app.toast(tr("Bake cancelled"));
        return;
    };
    if let Some(bytes) = png_bytes(&img) {
        if let Some(o) = app.scene.get_mut(target) {
            match kind {
                BakeKind::Normals => o.material.normal_tex.embed_force(&bytes, "image/png"),
                BakeKind::Ao => o.material.base_tex.embed_force(&bytes, "image/png"),
                BakeKind::Lit => {
                    // The image already holds the colour: do not tint it twice.
                    o.material.base_tex.embed_force(&bytes, "image/png");
                    o.material.base_color = [1.0, 1.0, 1.0, o.material.base_color[3]];
                }
            }
            if kind != BakeKind::Normals {
                o.material.base_tex.path.clear();
            } else {
                o.material.normal_tex.path.clear();
            }
        }
        app.label("Bake Texture");
        app.toast(tr("Bake finished: texture assigned to the material"));
    }
    let c = egui::ColorImage::from_rgba_unmultiplied([img.size as usize, img.size as usize], &img.rgba);
    app.bake.preview = Some(ctx.load_texture("bake_preview", c, egui::TextureOptions::LINEAR));
    app.bake.last_kind = kind;
    app.bake.last = Some(img);
}

/// Save the last bake as a PNG file.
pub fn save_to(app: &mut App, mut p: std::path::PathBuf) {
    let Some(img) = &app.bake.last else { return };
    if p.extension().is_none() {
        p.set_extension("png");
    }
    let r = png_bytes(img).ok_or_else(|| std::io::Error::other("encode")).and_then(|b| std::fs::write(&p, b));
    match r {
        Ok(()) => app.toast(format!("{} {}", tr("Saved"), p.display())),
        Err(e) => app.toast(format!("{}: {e}", tr("Could not save"))),
    }
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    if !app.bake.open {
        return;
    }
    let mut open = true;
    let busy = app.bake.busy();
    let target_name = app.active_object().filter(|o| o.mesh().is_some()).map(|o| o.name.clone());
    let others: Vec<(ObjId, String)> = app
        .scene
        .objects
        .iter()
        .filter(|o| o.mesh().is_some() && Some(o.id) != app.active())
        .map(|o| (o.id, o.name.clone()))
        .collect();
    let mut start_now = false;
    let mut cancel = false;
    let mut save = false;
    let screen = crate::ui::shell::safe_rect(ctx).size();
    let win = egui::Window::new(tr("Bake Textures"))
        .open(&mut open)
        .default_width(340.0f32.min(screen.x - 20.0))
        .max_height((screen.y - 60.0).max(200.0));
    crate::ui::shell::mobile_constrain_window(ctx, win).show(ctx, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, true]).show(ui, |ui| {
                match &target_name {
                    Some(n) => ui.label(RichText::new(format!("{}: {n}", tr("Bake onto"))).strong()),
                    None => ui.label(RichText::new(tr("Select a mesh object to bake")).weak()),
                };
                ui.add_space(4.0);
                let s = &mut app.bake.settings;
                ui.add_enabled_ui(!busy, |ui| {
                    ui.label(tr("Bake type"));
                    ui.horizontal_wrapped(|ui| {
                        for (k, tip) in [
                            (BakeKind::Ao, tr("Shadows in crevices, for a baked ambient shadow")),
                            (BakeKind::Normals, tr("Normal map copied from a detailed object")),
                            (BakeKind::Lit, tr("Base color with the scene lights and shadows")),
                        ] {
                            ui.selectable_value(&mut s.kind, k, kind_name(k)).on_hover_text(tip);
                        }
                    });
                    ui.label(tr("Resolution"));
                    ui.horizontal_wrapped(|ui| {
                        for px in [256u32, 512, 1024, 2048, 4096] {
                            ui.selectable_value(&mut s.size, px, px.to_string());
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label(tr("Margin"));
                        ui.add(egui::Slider::new(&mut s.margin, 0..=32).suffix(" px")).on_hover_text(tr("Pixels painted beyond UV islands so seams do not show"));
                    });
                    if s.kind != BakeKind::Normals {
                        ui.horizontal(|ui| {
                            ui.label(tr("Samples"));
                            ui.add(egui::Slider::new(&mut s.samples, 4..=256).logarithmic(true)).on_hover_text(tr("More samples = smoother result, slower bake"));
                        });
                    }
                    if s.kind != BakeKind::Lit {
                        ui.horizontal(|ui| {
                            ui.label(if s.kind == BakeKind::Normals { tr("Projection distance") } else { tr("Distance") });
                            ui.add(egui::DragValue::new(&mut s.distance).update_while_editing(false).speed(0.01).range(0.0..=1000.0).custom_formatter(|v, _| if v == 0.0 { tr("Auto").to_string() } else { format!("{v:.3}") }))
                                .on_hover_text(tr("How far to look for occluders or detail. 0 = automatic"));
                        });
                    }
                    if s.kind == BakeKind::Normals {
                        ui.label(tr("Detailed object"));
                        let cur = app.bake.source.and_then(|id| others.iter().find(|(i, _)| *i == id)).map(|(_, n)| n.clone()).unwrap_or_else(|| tr("Choose…").to_string());
                        egui::ComboBox::from_id_salt("bake_src").selected_text(cur).width(200.0).show_ui(ui, |ui| {
                            for (id, name) in &others {
                                ui.selectable_value(&mut app.bake.source, Some(*id), name);
                            }
                        });
                        if others.is_empty() {
                            ui.label(RichText::new(tr("Add the detailed model to the scene first")).weak().small());
                        }
                    }
                });
                ui.label(RichText::new(tr("Uses the object's UVs; unwraps automatically when it has none.")).weak().small());
                ui.add_space(6.0);
                if let Some(job) = &app.bake.job {
                    let f = job.ctl.fraction();
                    ui.add(egui::ProgressBar::new(f).show_percentage().animate(true));
                    if ui.add_sized([ui.available_width(), 32.0], egui::Button::new(format!("✖ {}", tr("Cancel")))).clicked() {
                        cancel = true;
                    }
                } else if ui.add_enabled(target_name.is_some(), egui::Button::new(RichText::new(format!("🔥 {}", tr("Bake"))).size(16.0)).min_size(egui::vec2(ui.available_width(), 34.0))).clicked() {
                    start_now = true;
                }
                if let Some(tex) = &app.bake.preview {
                    ui.separator();
                    ui.label(RichText::new(format!("{} — {}", tr("Last result"), kind_name(app.bake.last_kind))).strong());
                    let w = ui.available_width().min(160.0);
                    ui.image((tex.id(), egui::vec2(w, w)));
                    if ui.add_sized([ui.available_width(), 30.0], egui::Button::new(format!("💾 {}", tr("Save PNG…")))).clicked() {
                        save = true;
                    }
                }
            });
        });
    if cancel {
        if let Some(j) = &app.bake.job {
            j.ctl.cancel.store(true, Ordering::Relaxed);
        }
    }
    if start_now {
        start(app);
    }
    if save {
        crate::file_dialog::request_save_bake(app);
    }
    app.bake.open = open;
}
