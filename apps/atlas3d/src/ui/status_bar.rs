//! Quiet 24px Desktop Status Bar: pure-ASCII mode hints, tabular monospace scene
//! stats, and WCAG-safe Unsaved indicator (zero emojis, zero version clutter).

use crate::app::{App, Mode};
use crate::tr;
use crate::ui::icons::Icon;
use crate::ui::primitives::icon_button;
use crate::ui::tokens::{self, space, type_scale};
use eframe::egui::{self, FontId, Margin, Pos2, RichText, Stroke, Vec2};

/// Evaluated scene geometry counts (matches Modifier stack output while staying O(1) on unmodified meshes).
fn eval_scene_stats(app: &mut App) -> (usize, usize, usize) {
    let mut v = 0;
    let mut f = 0;
    let mut t = 0;
    let mut eval_ids = Vec::new();
    for o in &app.scene.objects {
        let has_active_mod =
            o.modifiers.iter().any(|m| m.enabled) || o.reduction > 0.0 || o.has_geometry_fx();
        if let Some(m) = o.mesh() {
            if has_active_mod {
                eval_ids.push(o.id);
            } else {
                v += m.verts.len();
                f += m.faces.len();
                t += m.tri_count();
            }
        } else if o.has_surface() {
            eval_ids.push(o.id);
        }
    }
    for id in eval_ids {
        if let Some((mesh, _)) = app.eval(id) {
            v += mesh.verts.len();
            f += mesh.faces.len();
            t += mesh.tri_count();
        } else if let Some(m) = app.scene.get(id).and_then(|o| o.mesh()) {
            v += m.verts.len();
            f += m.faces.len();
            t += m.tri_count();
        }
    }
    (v, f, t)
}

/// Render the docked 24px Desktop Status Bar.
pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let t = tokens::of(ui);
    let (v, f, tris) = eval_scene_stats(app);
    let obj_n = app.scene.objects.len();
    let frame = egui::Frame::NONE
        .fill(t.bg_panel)
        .inner_margin(Margin::symmetric(space::SM as i8, 0));

    let resp = egui::Panel::bottom("atlas_status_bar")
        .resizable(false)
        .exact_size(space::STATUS_H)
        .frame(frame)
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = space::SM;
                let hint = if crate::ui::shell::is_touch_ui(ui.ctx()) {
                    ""
                } else if app.xform.is_some() {
                    tr("Move pointer | X/Y/Z lock axis | Click confirm | Esc cancel")
                } else if app.mode == Mode::Pose {
                    tr("Click bone | R rotate | G move | I keyframe | Alt+R reset | Ctrl+Tab Object Mode")
                } else if app.mode == Mode::Edit
                    && app.active_object().is_some_and(|o| o.armature().is_some())
                {
                    tr("Click bone | E extrude | G/R/S transform | Tab Object Mode")
                } else if app.mode == Mode::Edit {
                    tr("Click select | Shift add | G/R/S transform | E extrude | Tab Object Mode")
                } else if app.mode == Mode::Paint {
                    tr("Drag paint | Ctrl+click clone source | Alt+drag orbit | P Object Mode")
                } else if app.mode == Mode::Sculpt {
                    tr("Drag sculpt | Shift+drag invert | Alt+drag orbit | V Object Mode")
                } else {
                    tr("Click select | Drag empty box select | Alt+drag orbit | Shift+A add | F3 search")
                };

                let mut stop = false;
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = space::SM;
                    let compact_stats = format!("{obj_n} {} / {tris} {}", tr("obj"), tr("tri"));
                    let full_tip = format!(
                        "{obj_n} {} | {v} {} | {f} {} | {tris} {}",
                        tr("objects"),
                        tr("verts"),
                        tr("faces"),
                        tr("tris")
                    );
                    ui.label(
                        RichText::new(compact_stats)
                            .font(FontId::monospace(type_scale::META))
                            .color(t.ink_muted),
                    )
                    .on_hover_text(full_tip);

                    if app.is_dirty() {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = space::XS;
                            ui.label(
                                RichText::new(tr("Unsaved"))
                                    .size(type_scale::META)
                                    .color(t.warn),
                            );
                            let (dot, _) =
                                ui.allocate_exact_size(Vec2::new(8.0, 12.0), egui::Sense::hover());
                            ui.painter().circle_filled(dot.center(), 3.0, t.warn);
                        });
                    }

                    if let Some(job) = &app.render_job {
                        if job.encoding.is_none()
                            && icon_button(
                                ui,
                                Some(Icon::Close),
                                tr("Stop"),
                                false,
                                Vec2::new(0.0, 20.0),
                            )
                            .on_hover_text(tr("Stop the render (a progressive image keeps what is ready)"))
                            .clicked()
                        {
                            stop = true;
                        }
                        let txt = if job.encoding.is_some() {
                            tr("Joining the video and the sound...").to_string()
                        } else if let Some(p) = app.rq.pass_text() {
                            p
                        } else if job.anim {
                            format!("{} {} / {}", tr("Rendering frame"), job.frame, app.scene.frame_end)
                        } else {
                            tr("Rendering...").into()
                        };
                        ui.label(RichText::new(txt).size(type_scale::META).color(t.ink_secondary));
                        ui.spinner();
                    }

                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(hint)
                                    .size(type_scale::META)
                                    .color(t.ink_muted),
                            )
                            .truncate(),
                        );
                    });
                });

                if stop {
                    app.stop_render();
                }
            });
        });

    let rect = resp.response.rect;
    let y = rect.top() + 0.5;
    ui.painter().line_segment(
        [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
        Stroke::new(1.0, t.hairline),
    );
}
