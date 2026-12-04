//! UV Editor window: view the texture and UV islands, select/move/scale
//! corners with mouse or touch. Also hosts the unwrap commands and the
//! material texture pickers.

use crate::actions::Act;
use crate::app::{App, Mode};
use crate::tr;
use atlas_core::glam::Vec2;
use atlas_core::scene::{Material, ObjId};
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke};
use std::collections::{HashMap, HashSet};

fn active_mesh(app: &App) -> Option<ObjId> {
    let id = app.active()?;
    app.scene.get(id).and_then(|o| o.mesh().map(|_| id))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UnwrapKind {
    Smart,
    Box,
    Planar,
    Cylindrical,
    Spherical,
}

/// Run an unwrap on the active mesh (selected faces in Edit Mode, else all).
pub fn unwrap(app: &mut App, kind: UnwrapKind) {
    let Some(id) = active_mesh(app) else { return };
    let faces: Option<Vec<usize>> = if app.mode == Mode::Edit {
        let sel = app.scene.get(id).and_then(|o| o.mesh().map(|m| m.selected_faces(&app.edit_sel))).unwrap_or_default();
        if sel.is_empty() { None } else { Some(sel) }
    } else {
        None
    };
    let label = match kind {
        UnwrapKind::Smart => Act::UnwrapSmart.label(),
        UnwrapKind::Box => Act::UnwrapBox.label(),
        UnwrapKind::Planar => Act::UnwrapPlanar.label(),
        UnwrapKind::Cylindrical => Act::UnwrapCylindrical.label(),
        UnwrapKind::Spherical => Act::UnwrapSpherical.label(),
    };
    if let Some(m) = app.scene.get_mut(id).and_then(|o| o.mesh_mut()) {
        let f = faces.as_deref();
        match kind {
            UnwrapKind::Smart => m.unwrap_smart(f),
            UnwrapKind::Box => m.unwrap_box(f),
            UnwrapKind::Planar => {
                let a = m.dominant_axis(f);
                m.unwrap_planar(f, a);
            }
            UnwrapKind::Cylindrical => m.unwrap_cylindrical(f),
            UnwrapKind::Spherical => m.unwrap_spherical(f),
        }
    }
    app.label(label);
    app.uv_sel.clear();
    app.uv_adjust = (1.0, 0.0);
}

pub fn advanced(app: &mut App, action: Act) {
    let Some(id) = active_mesh(app) else { return };
    let faces = if app.mode == Mode::Edit {
        app.scene.get(id).and_then(|o| o.mesh()).map(|m| m.selected_faces(&app.edit_sel)).filter(|s| !s.is_empty())
    } else { None };
    let margin = app.uv_margin;
    let mut fallback = 0;
    let mut auto_seams_added: Option<usize> = None;
    let mut efficiency: Option<(f32, usize)> = None;
    if let Some(m) = app.scene.get_mut(id).and_then(|o| o.mesh_mut()) {
        match action {
            Act::UnwrapSeams => {
                fallback = m.unwrap_seams(faces.as_deref(), margin);
                efficiency = Some(m.uv_efficiency());
            }
            Act::UnwrapSlim => {
                if !m.unwrap_slim(faces.as_deref(), margin) {
                    fallback = 1;
                }
                efficiency = Some(m.uv_efficiency());
            }
            Act::UvAutoSeam => {
                let added = m.auto_mark_seams(60.0);
                auto_seams_added = Some(added);
            }
            Act::UvRelax => {
                fallback = m.relax_uv(faces.as_deref());
                efficiency = Some(m.uv_efficiency());
            }
            Act::UvPack => {
                let metrics = m.pack_uv_metrics(faces.as_deref(), margin);
                let (area_eff, flipped) = m.uv_efficiency();
                let eff = metrics.bbox_utilization.max(area_eff).clamp(0.0, 1.0);
                efficiency = Some((eff, flipped));
            }
            _ => return,
        }
    }
    if let Some(eff) = efficiency {
        app.ui_state.uv_last_efficiency = Some(eff);
    }
    app.label(action.label());
    app.uv_open = true;
    app.uv_sel.clear();
    if let Some(n) = auto_seams_added {
        app.toast(format!("{}: {n}", tr("Auto-seam edges marked")));
    } else if fallback > 0 {
        app.toast(format!("{}: {fallback}", tr("UV fallback islands (closed, degenerate or solver limit); relax keeps failed islands")));
    }
}

pub fn request_template_save(app: &mut App, path: std::path::PathBuf) {
    if path.exists() { app.ui_state.confirm = Some(crate::app::Confirm::UvTemplate(path)); }
    else { save_template(app, path); }
}

pub fn save_template(app: &mut App, path: std::path::PathBuf) {
    let Some(id) = active_mesh(app) else { return };
    let Some(mesh) = app.scene.get(id).and_then(|o| o.mesh()) else { return };
    let mut image = image::RgbaImage::new(1024, 1024);
    for (fi, face) in mesh.faces.iter().enumerate() {
        for k in 0..face.len() {
            let a = mesh.uv_corner(fi, k); let b = mesh.uv_corner(fi, (k + 1) % face.len());
            if !a.is_finite() || !b.is_finite() { continue; }
            // Bound work for tiled/out-of-square coordinates without wrapping long edges.
            let a = a.clamp(Vec2::ZERO, Vec2::ONE); let b = b.clamp(Vec2::ZERO, Vec2::ONE);
            let steps = ((b - a).abs().max_element() * 1023.0).ceil() as usize;
            for i in 0..=steps {
                let p = a.lerp(b, i as f32 / steps.max(1) as f32);
                image.put_pixel((p.x * 1023.0).round() as u32, ((1.0-p.y)*1023.0).round() as u32, image::Rgba([0,0,0,255]));
            }
        }
    }
    match image.save(&path) {
        Ok(()) => app.toast(format!("{} {}", tr("Saved"), path.display())),
        Err(e) => app.toast(format!("{}: {e}", tr("Could not save"))),
    }
}

// ------------------------------------------------------------------ window

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum UvDragMode {
    Move,
    Scale,
    Box,
}

/// An in-progress drag inside the UV canvas.
#[derive(Clone, Debug)]
pub struct UvDrag {
    mode: UvDragMode,
    start_uv: Vec2,
    start_px: Pos2,
    cur_uv: Vec2,
    orig: HashMap<(u32, u32), Vec2>,
    center: Vec2,
    add: bool,
}

pub fn uv_window(app: &mut App, ctx: &egui::Context) {
    if !app.uv_open {
        return;
    }
    let mut open = true;
    let win = egui::Window::new(tr("UV Editor")).open(&mut open).default_size([620.0, 700.0]);
    crate::ui::shell::mobile_constrain_window(ctx, win).show(ctx, |ui| uv_body(app, ui));
    app.uv_open = open;
}

fn uv_body(app: &mut App, ui: &mut egui::Ui) {
    use crate::ui::icons::Icon;
    use crate::ui::primitives::{pill_toggle_button, secondary_button};
    use crate::ui::scrub::elastic_scrub_w;
    use crate::ui::tokens;

    let Some(id) = active_mesh(app) else {
        ui.label(egui::RichText::new(tr("Select a mesh object to edit its UVs.")).weak());
        return;
    };
    let row_h = tokens::row_height(ui);
    ui.horizontal_wrapped(|ui| {
        ui.menu_button(tr("Unwrap"), |ui| {
            ui.set_min_width(180.0);
            for a in [
                Act::UnwrapSlim,
                Act::UvAutoSeam,
                Act::UnwrapSmart,
                Act::UnwrapSeams,
                Act::UnwrapBox,
                Act::UnwrapPlanar,
                Act::UnwrapCylindrical,
                Act::UnwrapSpherical,
                Act::UvClear,
            ] {
                let tip = match a {
                    Act::UvClear => tr("Remove all UVs from this mesh"),
                    Act::UvAutoSeam => tr("Automatically mark seams on sharp edges"),
                    Act::UnwrapSlim => tr("Bijective low-distortion SLIM unwrap with Skyline packing"),
                    _ => tr("Unwrap the selected faces (Edit Mode) or the whole mesh"),
                };
                if ui.button(tr(a.label())).on_hover_text(tip).clicked() {
                    a.run(app, ui.ctx());
                    ui.close();
                }
            }
        });
        if secondary_button(ui, None, tr("SLIM Unwrap"), egui::Vec2::new(0.0, row_h))
            .on_hover_text(tr("Bijective low-distortion SLIM unwrap with Skyline packing"))
            .clicked()
        {
            Act::UnwrapSlim.run(app, ui.ctx());
        }
        if secondary_button(ui, None, tr("Auto-Seam"), egui::Vec2::new(0.0, row_h))
            .on_hover_text(tr("Automatically mark seams on sharp edges"))
            .clicked()
        {
            Act::UvAutoSeam.run(app, ui.ctx());
        }
        if secondary_button(ui, None, tr("Relax"), egui::Vec2::new(0.0, row_h)).clicked() {
            Act::UvRelax.run(app, ui.ctx());
        }
        if secondary_button(ui, None, tr("Skyline Pack"), egui::Vec2::new(0.0, row_h)).clicked() {
            Act::UvPack.run(app, ui.ctx());
        }
        if pill_toggle_button(ui, None, tr("Stretch"), app.uv_stretch, egui::Vec2::new(0.0, row_h)).clicked() {
            Act::UvStretch.run(app, ui.ctx());
        }
        if secondary_button(ui, Some(Icon::Save), tr("Export PNG"), egui::Vec2::new(0.0, row_h))
            .on_hover_text(tr(Act::UvTemplate.label()))
            .clicked()
        {
            Act::UvTemplate.run(app, ui.ctx());
        }
        elastic_scrub_w(
            ui,
            "uv_margin_scrub",
            tr("Margin"),
            &mut app.uv_margin,
            0.0,
            0.1,
            0.002,
            "",
            false,
            Some(128.0),
        );
    });
    if app.uv_stretch {
        ui.label(tr("Stretch: blue shrunk | green average | red enlarged"));
    }
    let paint_uv = crate::paint_tool::painting_texture(app);
    if paint_uv {
        crate::paint_tool::uv_bar(app, ui);
    }
    ui.separator();

    let mesh = app.scene.get(id).unwrap().mesh().unwrap().clone();
    let mat = app.scene.get(id).unwrap().material.clone();
    let avail = ui.available_size();
    let side = avail.x.min(avail.y - 96.0).max(220.0);
    let (resp, painter) = ui.allocate_painter(egui::vec2(side, side), Sense::click_and_drag());
    let rect = resp.rect;
    let pad = 14.0;
    let span = (side - pad * 2.0).max(1.0);
    let to_screen = |uv: Vec2| Pos2::new(rect.min.x + pad + uv.x * span, rect.min.y + pad + (1.0 - uv.y) * span);
    let to_uv = |p: Pos2| Vec2::new((p.x - rect.min.x - pad) / span, 1.0 - (p.y - rect.min.y - pad) / span);

    // Background: the base texture, or a checkerboard when there is none.
    let unit = Rect::from_min_max(to_screen(Vec2::new(0.0, 1.0)), to_screen(Vec2::new(1.0, 0.0)));
    painter.rect_filled(rect, 4.0, ui.visuals().extreme_bg_color);
    let base_dir = app.file.as_ref().and_then(|p| p.parent().map(|p| p.to_path_buf()));
    // A texture being painted comes straight from its canvas.
    let slot_key = mat.base_tex.key();
    let live = app.paint.live_image(id, &slot_key);
    let img = live.or_else(|| app.tex_cache.get(&mat.base_tex, base_dir.as_deref()));
    let key = format!("{slot_key}#{}", app.paint.live_rev(id, &slot_key).unwrap_or(0));
    if app.uv_tex.as_ref().is_none_or(|(k, _)| *k != key) {
        app.uv_tex = img.as_ref().map(|im| {
            let c = egui::ColorImage::from_rgba_unmultiplied([im.width as usize, im.height as usize], &im.rgba);
            (key.clone(), ui.ctx().load_texture("uv_tex", c, egui::TextureOptions::LINEAR))
        });
    }
    if let Some((_, tex)) = &app.uv_tex {
        painter.image(tex.id(), unit, Rect::from_min_max(Pos2::new(0.0, 1.0), Pos2::new(1.0, 0.0)), Color32::WHITE);
    } else {
        let n = 8;
        for j in 0..n {
            for i in 0..n {
                let c = if (i + j) % 2 == 0 { Color32::from_gray(70) } else { Color32::from_gray(52) };
                painter.rect_filled(
                    Rect::from_min_max(
                        to_screen(Vec2::new(i as f32 / n as f32, 1.0 - j as f32 / n as f32)),
                        to_screen(Vec2::new((i + 1) as f32 / n as f32, 1.0 - (j + 1) as f32 / n as f32)),
                    ),
                    0.0,
                    c,
                );
            }
        }
    }
    painter.rect_stroke(unit, 0.0, Stroke::new(1.5, Color32::from_gray(180)), egui::StrokeKind::Outside);
    // Grid quarters.
    for q in [0.25, 0.5, 0.75] {
        painter.line_segment([to_screen(Vec2::new(q, 0.0)), to_screen(Vec2::new(q, 1.0))], Stroke::new(1.0, Color32::from_white_alpha(18)));
        painter.line_segment([to_screen(Vec2::new(0.0, q)), to_screen(Vec2::new(1.0, q))], Stroke::new(1.0, Color32::from_white_alpha(18)));
    }

    // Islands: face loops + corners.
    let stretch = mesh.uv_stretch();
    let sel = &app.uv_sel;
    for (fi, f) in mesh.faces.iter().enumerate() {
        let pts: Vec<Pos2> = (0..f.len()).map(|k| to_screen(mesh.uv_corner(fi, k))).collect();
        if pts.len() < 3 {
            continue;
        }
        let face_sel = (0..f.len()).all(|k| sel.contains(&(fi as u32, k as u32)));
        if app.uv_stretch {
            let ratio = stretch[fi];
            let color = if ratio < 0.8 { Color32::from_rgba_unmultiplied(40,90,255,100) } else if ratio > 1.2 { Color32::from_rgba_unmultiplied(255,60,40,100) } else { Color32::from_rgba_unmultiplied(40,210,90,100) };
            for k in 1..pts.len()-1 { painter.add(egui::Shape::convex_polygon(vec![pts[0],pts[k],pts[k+1]],color,Stroke::NONE)); }
        }
        if face_sel {
            painter.add(egui::Shape::convex_polygon(pts.clone(), Color32::from_rgba_premultiplied(255, 150, 50, 60), Stroke::NONE));
        }
        painter.add(egui::Shape::closed_line(pts.clone(), Stroke::new(1.0, if face_sel { Color32::from_rgb(255, 170, 60) } else { Color32::from_rgb(140, 180, 230) })));
        for (k, p) in pts.iter().enumerate() {
            let s = sel.contains(&(fi as u32, k as u32));
            painter.circle_filled(*p, if s { 4.5 } else { 2.5 }, if s { Color32::from_rgb(255, 170, 60) } else { Color32::from_rgb(200, 210, 225) });
        }
    }

    // ------------------------------------------------------------ interaction
    let tol = if app.prefs.touch { 22.0 } else { 12.0 };
    let corner_at = |p: Pos2| -> Option<(u32, u32)> {
        let mut best: Option<(f32, (u32, u32))> = None;
        for (fi, f) in mesh.faces.iter().enumerate() {
            for k in 0..f.len() {
                let d = to_screen(mesh.uv_corner(fi, k)).distance(p);
                if d < tol && best.is_none_or(|(bd, _)| d < bd) {
                    best = Some((d, (fi as u32, k as u32)));
                }
            }
        }
        best.map(|b| b.1)
    };
    let face_at = |p: Pos2| -> Option<u32> {
        for (fi, f) in mesh.faces.iter().enumerate() {
            let pts: Vec<Pos2> = (0..f.len()).map(|k| to_screen(mesh.uv_corner(fi, k))).collect();
            if point_in_poly(p, &pts) {
                return Some(fi as u32);
            }
        }
        None
    };

    if !paint_uv && resp.drag_started_by(egui::PointerButton::Primary) && app.uv_drag.is_none() {
        let add = ui.ctx().input(|i| i.modifiers.shift);
        if let Some(p) = resp.interact_pointer_pos() {
            if let Some(c) = corner_at(p) {
                if add {
                    if !app.uv_sel.insert(c) {
                        app.uv_sel.remove(&c);
                    }
                } else if !app.uv_sel.contains(&c) {
                    app.uv_sel = HashSet::from([c]);
                }
                app.uv_drag = Some(begin_drag(&mesh, &app.uv_sel, UvDragMode::Move, p, to_uv(p), add));
                app.label("Edit UVs");
            } else if let Some(fi) = face_at(p) {
                let corners: HashSet<(u32, u32)> = (0..mesh.faces[fi as usize].len()).map(|k| (fi, k as u32)).collect();
                if add {
                    app.uv_sel.extend(corners);
                } else {
                    app.uv_sel = corners;
                }
                app.uv_drag = Some(begin_drag(&mesh, &app.uv_sel, UvDragMode::Move, p, to_uv(p), add));
                app.label("Edit UVs");
            } else {
                if !add {
                    app.uv_sel.clear();
                }
                let uv = to_uv(p);
                app.uv_drag = Some(UvDrag { mode: UvDragMode::Box, start_uv: uv, start_px: p, cur_uv: uv, orig: HashMap::new(), center: uv, add });
            }
        }
    }
    if !paint_uv && resp.drag_started_by(egui::PointerButton::Secondary) && app.uv_drag.is_none() && !app.uv_sel.is_empty() {
        if let Some(p) = resp.interact_pointer_pos() {
            app.uv_drag = Some(begin_drag(&mesh, &app.uv_sel, UvDragMode::Scale, p, to_uv(p), false));
            app.label("Edit UVs");
        }
    }
    if let Some(drag) = app.uv_drag.clone() {
        let cur_p = resp.interact_pointer_pos();
        let cur_uv = cur_p.map(to_uv).unwrap_or(drag.cur_uv);
        match drag.mode {
            UvDragMode::Move => {
                if resp.dragged_by(egui::PointerButton::Primary) {
                    let d = cur_uv - drag.start_uv;
                    if let Some(m) = app.scene.get_mut(id).and_then(|o| o.mesh_mut()) {
                        m.fix_uvs();
                        let ops: HashMap<(u32, u32), Vec2> = drag.orig.iter().map(|(c, u0)| (*c, *u0 + d)).collect();
                        write_corners(m, &ops);
                    }
                }
            }
            UvDragMode::Scale => {
                if resp.dragged_by(egui::PointerButton::Secondary) {
                    let d0 = (drag.start_px - to_screen(drag.center)).length().max(4.0);
                    let f = ((cur_p.unwrap_or(drag.start_px) - to_screen(drag.center)).length() / d0).clamp(0.01, 100.0);
                    if let Some(m) = app.scene.get_mut(id).and_then(|o| o.mesh_mut()) {
                        m.fix_uvs();
                        let ops: HashMap<(u32, u32), Vec2> =
                            drag.orig.iter().map(|(c, u0)| (*c, drag.center + (*u0 - drag.center) * f)).collect();
                        write_corners(m, &ops);
                    }
                }
            }
            UvDragMode::Box => {
                if resp.dragged_by(egui::PointerButton::Primary) {
                    if let Some(d) = app.uv_drag.as_mut() {
                        d.cur_uv = cur_uv;
                    }
                    let r = Rect::from_two_pos(to_screen(drag.start_uv), to_screen(cur_uv));
                    painter.rect(r, 0.0, Color32::from_white_alpha(14), Stroke::new(1.0, Color32::WHITE), egui::StrokeKind::Inside);
                }
            }
        }
        let down = ui.ctx().input(|i| i.pointer.any_down());
        if !down {
            if drag.mode == UvDragMode::Box {
                let r = Rect::from_two_pos(to_screen(drag.start_uv), to_screen(cur_uv));
                let mut hit = HashSet::new();
                for (fi, f) in mesh.faces.iter().enumerate() {
                    for k in 0..f.len() {
                        if r.contains(to_screen(mesh.uv_corner(fi, k))) {
                            hit.insert((fi as u32, k as u32));
                        }
                    }
                }
                if drag.add {
                    app.uv_sel.extend(hit);
                } else {
                    app.uv_sel = hit;
                }
                app.uv_adjust = (1.0, 0.0);
            }
            app.uv_drag = None;
        }
    }
    if paint_uv {
        let ctx = ui.ctx().clone();
        crate::paint_tool::uv_input(app, &ctx, &painter, id, &resp, to_uv, span);
        resp.on_hover_text(tr("Drag to paint on the texture | Ctrl+click sets the clone source"));
    } else {
        resp.on_hover_text(tr("Click a corner or face to select | drag to move | right-drag to scale | drag empty space to box-select | Shift adds"));
    }

    // ------------------------------------------------------------ adjusters
    ui.separator();
    ui.horizontal(|ui| {
        ui.label(tr("Scale"));
        let mut s = app.uv_adjust.0;
        if ui.add(egui::Slider::new(&mut s, 0.25..=4.0)).changed() {
            transform_selection(app, id, s / app.uv_adjust.0, 0.0);
            app.uv_adjust.0 = s;
        }
        ui.label(tr("Rotate"));
        let mut r = app.uv_adjust.1;
        if ui.add(egui::Slider::new(&mut r, -180.0..=180.0).suffix(" deg")).changed() {
            transform_selection(app, id, 1.0, (r - app.uv_adjust.1).to_radians());
            app.uv_adjust.1 = r;
        }
        if ui.small_button(tr("Reset")).on_hover_text(tr("Reset the Scale and Rotate sliders")).clicked() {
            app.uv_adjust = (1.0, 0.0);
        }
    });
    let n = mesh.uvs.iter().map(|u| u.len()).sum::<usize>();
    let (eff, flipped) = app.ui_state.uv_last_efficiency.unwrap_or_else(|| mesh.uv_efficiency());
    let eff_pct = (eff * 100.0).round().clamp(0.0, 100.0);
    let flipped_str = if flipped > 0 {
        format!(" | {}: {flipped}", tr("Flipped"))
    } else {
        String::new()
    };
    ui.label(
        egui::RichText::new(format!(
            "{}: {n} | {}: {} | {}: {eff_pct:.0}%{flipped_str}",
            tr("UV corners"),
            tr("selected"),
            app.uv_sel.len(),
            tr("UV Efficiency"),
        ))
        .weak()
        .small(),
    );
}

/// Capture the selection at the start of a move/scale drag.
fn begin_drag(mesh: &atlas_core::mesh::Mesh, sel: &HashSet<(u32, u32)>, mode: UvDragMode, p: Pos2, uv: Vec2, add: bool) -> UvDrag {
    let mut orig = HashMap::new();
    let mut c = Vec2::ZERO;
    for &(fi, k) in sel {
        let u = mesh.uv_corner(fi as usize, k as usize);
        orig.insert((fi, k), u);
        c += u;
    }
    c /= orig.len().max(1) as f32;
    UvDrag { mode, start_uv: uv, start_px: p, cur_uv: uv, orig, center: c, add }
}

/// Scale (around the selection center) + rotate the selected corners.
fn transform_selection(app: &mut App, id: ObjId, scale: f32, rot: f32) {
    if app.uv_sel.is_empty() || !scale.is_finite() || !rot.is_finite() {
        return;
    }
    let sel = app.uv_sel.clone();
    if let Some(m) = app.scene.get_mut(id).and_then(|o| o.mesh_mut()) {
        m.fix_uvs();
        let mut c = Vec2::ZERO;
        for &(fi, k) in &sel {
            c += m.uv_corner(fi as usize, k as usize);
        }
        c /= sel.len() as f32;
        let (s, r) = rot.sin_cos();
        let mut ops = HashMap::new();
        for &(fi, k) in &sel {
            let d = (m.uv_corner(fi as usize, k as usize) - c) * scale;
            ops.insert((fi, k), c + Vec2::new(d.x * r - d.y * s, d.x * s + d.y * r));
        }
        write_corners(m, &ops);
    }
    app.label("Edit UVs");
}

/// Write transformed corners back, grouped by face so each
/// `set_face_uvs` call keeps all of the face's corners.
fn write_corners(mesh: &mut atlas_core::mesh::Mesh, ops: &HashMap<(u32, u32), Vec2>) {
    let mut by_face: HashMap<u32, Vec<Vec2>> = HashMap::new();
    for (fi, _) in ops.keys() {
        by_face.entry(*fi).or_insert_with(|| mesh.face_uvs(*fi as usize));
    }
    for ((fi, k), u) in ops {
        if let Some(f) = by_face.get_mut(fi) {
            if let Some(slot) = f.get_mut(*k as usize) {
                *slot = *u;
            }
        }
    }
    for (fi, u) in by_face {
        mesh.set_face_uvs(fi as usize, &u);
    }
}

fn point_in_poly(p: Pos2, poly: &[Pos2]) -> bool {
    let mut inside = false;
    let mut j = poly.len().wrapping_sub(1);
    for i in 0..poly.len() {
        let (a, b) = (poly[j], poly[i]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y).max(1e-9) + a.x {
            inside = !inside;
        }
        j = i;
    }
    inside
}

// ------------------------------------------------------------------ material

/// Texture rows for the Material tab (works on the edited copy; the caller
/// commits it like the other material fields).
pub fn material_textures_ui(app: &mut App, ui: &mut egui::Ui, m: &mut Material) {
    use crate::ui::icons::Icon;
    use crate::ui::primitives::{hairline_sep, icon_button, secondary_button};
    use crate::ui::tokens::{self, space};
    let t = tokens::of(ui);
    let row_h = tokens::row_height(ui);
    hairline_sep(ui);
    ui.label(egui::RichText::new(tr("Textures")).color(t.ink_primary));
    ui.label(egui::RichText::new(tr("Textures show in Material Preview and renders. Small images are embedded in the file.")).color(t.ink_muted).small());
    ui.add_space(space::XS);
    let base_dir = app.file.as_ref().and_then(|p| p.parent().map(|p| p.to_path_buf()));
    for (slot, tag) in [(&mut m.base_tex, "base"), (&mut m.normal_tex, "normal"), (&mut m.emit_tex, "emit")] {
        // Literals stay inside tr() so the translation test sees them.
        let (name, tip) = match tag {
            "base" => (tr("Base Color"), tr("Image multiplied with the base color")),
            "normal" => (tr("Normal"), tr("Normal map for small surface detail")),
            _ => (tr("Emission"), tr("Image multiplied with the emission")),
        };
        ui.horizontal(|ui| {
            ui.allocate_ui_with_layout(
                egui::Vec2::new(72.0, row_h),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.add(egui::Label::new(egui::RichText::new(name).color(t.ink_secondary)).truncate());
                },
            );
            let img = app.tex_cache.get(slot, base_dir.as_deref());
            if let Some(im) = &img {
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
            if slot.empty() {
                if secondary_button(ui, None, tr("Choose image..."), egui::Vec2::ZERO).on_hover_text(tip).clicked() {
                    #[cfg(not(target_os = "android"))]
                    crate::textures::TextureCache::pick_file(slot);
                    #[cfg(target_os = "android")]
                    if let Some(id) = app.active() {
                        crate::file_dialog::request_texture(app, id, tag);
                    }
                }
            } else {
                ui.label(slot.display_name()).on_hover_text(slot.path.clone());
                if icon_button(ui, Some(Icon::Trash), "", false, egui::Vec2::splat(row_h))
                    .on_hover_text(tr("Remove texture"))
                    .clicked()
                {
                    slot.clear();
                }
            }
        });
    }
    ui.add_space(space::XS);
    ui.horizontal_wrapped(|ui| {
        if secondary_button(ui, Some(Icon::Uv), tr("Open UV Editor"), egui::Vec2::ZERO).on_hover_text("U").clicked() {
            app.uv_open = true;
        }
        if secondary_button(ui, Some(Icon::Sun), tr("Bake Textures..."), egui::Vec2::ZERO)
            .on_hover_text(tr("Bake occlusion, normals or lighting into an image"))
            .clicked()
        {
            crate::ui_bake::open(app);
        }
    });
}
