//! Unified Timeline / Dope Sheet / Curves panel (136px Desktop / 84pt Mobile).
//! 100% native vector icons, Cool Slate-Lavender playhead, and compact single-row
//! mobile transport so the scrubbable track always gets >= 44pt height.

use crate::actions::Act;
use crate::app::{App, Mode};
use crate::tr;
use crate::ui::icons::{self, Icon};
use crate::ui::primitives::{
    dropdown_button, hairline_sep, hairline_vsep, icon_button, menu_row, paint_well, segmented_bar,
    toggle_row,
};
use crate::ui::tokens::{self, radius, space, type_scale};
use atlas_core::anim::Interp;
use atlas_core::scene::ObjId;
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Margin, Pos2, Rect, RichText, Sense, Shape,
    Stroke, StrokeKind, Vec2,
};

/// Docked Desktop Timeline / Dope Sheet / Graph Editor bottom panel.
pub fn show_desktop(app: &mut App, ui: &mut egui::Ui) {
    let t = tokens::of(ui);
    let h = ui.ctx().content_rect().height();
    let (id, default_h) = if app.graph.open {
        ("atlas_graph_panel", 280.0)
    } else if app.dope.open {
        ("atlas_dope_panel", 240.0)
    } else if app.ui_state.nla_open {
        ("atlas_nla_panel", 210.0)
    } else {
        ("atlas_timeline_panel", app.prefs.timeline_height.clamp(124.0, 240.0))
    };

    let frame = egui::Frame::NONE
        .fill(t.bg_panel)
        .inner_margin(Margin::symmetric(space::SM as i8, 4));

    let resp = egui::Panel::bottom(id)
        .resizable(true)
        .default_size(default_h)
        .size_range(112.0..=(h * 0.52).max(160.0))
        .frame(frame)
        .show(ui, |ui| {
            if !app.graph.open && !app.dope.open && !app.ui_state.nla_open {
                app.prefs.timeline_height = ui.max_rect().height().clamp(112.0, 280.0);
            }
            show_contents(app, ui, false, None);
        });

    let rect = resp.response.rect;
    let y = rect.top() + 0.5;
    ui.painter().line_segment(
        [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
        Stroke::new(1.0, t.hairline),
    );
}

/// Compact 92pt Mobile Timeline Strip (`44pt` single-row transport + `44pt` keyframe track).
/// Automatically expands slightly when user explicitly switches to Dope Sheet or Curves.
pub fn show_mobile(app: &mut App, ui: &mut egui::Ui, close_timeline: &mut bool) {
    let t = tokens::of(ui);
    let ins = crate::ui::shell::safe_insets(ui.ctx());
    let h = ui.ctx().content_rect().height();
    let pad_l = (6.0 + ins.left).round().clamp(6.0, 48.0) as i8;
    let pad_r = (6.0 + ins.right).round().clamp(6.0, 48.0) as i8;
    let pad_b = (4.0 + ins.bottom).round().clamp(4.0, 56.0) as i8;
    let panel_h = if app.graph.open || app.dope.open || app.ui_state.nla_open {
        (h * 0.48 + f32::from(pad_b)).clamp(168.0, h * 0.65)
    } else {
        92.0 + f32::from(pad_b)
    };

    let frame = egui::Frame::NONE
        .fill(t.bg_panel)
        .inner_margin(Margin {
            left: pad_l,
            right: pad_r,
            top: 2,
            bottom: pad_b,
        });

    let resp = egui::Panel::bottom("atlas_mobile_timeline_strip")
        .resizable(false)
        .exact_size(panel_h)
        .frame(frame)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            show_contents(app, ui, true, Some(close_timeline));
        });

    let rect = resp.response.rect;
    let y = rect.top() + 0.5;
    ui.painter().line_segment(
        [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
        Stroke::new(1.0, t.hairline),
    );
}

/// Shared timeline header + canvas body (called by both Desktop and Mobile layouts).
pub fn show_contents(
    app: &mut App,
    ui: &mut egui::Ui,
    compact: bool,
    close_timeline: Option<&mut bool>,
) {
    if compact {
        compact_header(app, ui, close_timeline);
    } else {
        desktop_header(app, ui);
    }
    if app.graph.open {
        let narrow = compact || ui.available_width() < 700.0;
        crate::graph_editor::show(app, ui, narrow);
    } else if app.dope.open {
        crate::dopesheet::show(app, ui, compact || ui.available_width() < 700.0);
    } else if app.ui_state.nla_open {
        crate::ui_nla::timeline_view(app, ui, compact);
    } else {
        track_area(app, ui, compact);
    }
}

pub(crate) fn active_view_idx(app: &App) -> usize {
    if app.graph.open {
        2
    } else if app.dope.open {
        1
    } else if app.ui_state.nla_open {
        3
    } else {
        0
    }
}

pub(crate) fn set_view_idx(app: &mut App, idx: usize) {
    match idx {
        0 => {
            app.graph.open = false;
            app.dope.open = false;
            app.ui_state.nla_open = false;
        }
        1 => {
            app.ui_state.nla_open = false;
            crate::dopesheet::open(app);
        }
        2 => {
            app.graph.open = true;
            app.dope.open = false;
            app.ui_state.nla_open = false;
        }
        _ => {
            app.graph.open = false;
            app.dope.open = false;
            app.ui_state.nla_open = true;
        }
    }
}

/// Apply an easing / interpolation mode to selected keys (or keys at the current
/// frame on selected objects when in Timeline summary view) and update `app.interp`.
fn apply_quick_easing(app: &mut App, interp: Interp) {
    app.interp = interp;
    if !app.graph.selected.is_empty() {
        crate::graph_editor::set_interp(app, interp);
        return;
    }
    let f = app.frame.round();
    let mut changed = false;
    for id in app.selection.clone() {
        if let Some(o) = app.scene.get_mut(id) {
            for c in o.action.curves.values_mut() {
                for k in &mut c.keys {
                    if (k.frame - f).abs() < 0.5 {
                        k.interp = interp;
                        changed = true;
                    }
                }
            }
        }
    }
    if changed {
        app.scene.apply_animation(app.frame);
        app.label("Set Interpolation");
    }
}

/// True when keys are selected in Dope Sheet / Curves or selected objects have a key on this frame.
fn has_active_keys_for_easing(app: &App) -> bool {
    if !app.graph.selected.is_empty() {
        return true;
    }
    let f = app.frame.round();
    app.selection.iter().any(|id| {
        app.scene.get(*id).is_some_and(|o| {
            o.action
                .curves
                .values()
                .any(|c| c.keys.iter().any(|k| (k.frame - f).abs() < 0.5))
        })
    })
}

/// Current interpolation of selected keys (falling back to `app.interp`).
fn active_easing_interp(app: &App) -> Interp {
    if let Some(kr) = app.graph.selected.iter().next() {
        if let Some(k) = app
            .scene
            .get(kr.obj)
            .and_then(|o| o.action.curves.get(&kr.path))
            .and_then(|c| c.keys.get(kr.idx))
        {
            return k.interp;
        }
    }
    let f = app.frame.round();
    for &id in &app.selection {
        if let Some(o) = app.scene.get(id) {
            for c in o.action.curves.values() {
                if let Some(k) = c.keys.iter().find(|k| (k.frame - f).abs() < 0.5) {
                    return k.interp;
                }
            }
        }
    }
    app.interp
}

fn desktop_header(app: &mut App, ui: &mut egui::Ui) {
    let t = tokens::of(ui);
    let h = space::ROW_DESKTOP;
    let sq = Vec2::new(28.0, h);

    egui::ScrollArea::horizontal()
        .id_salt("atlas_tl_hdr_desktop")
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = space::XS;

                // Left: connected [Timeline | Dope Sheet | Curves | NLA] + Onion + Paths
                let mut view_idx = active_view_idx(app);
                let labels = [tr("Timeline"), tr("Dope Sheet"), tr("Curves"), tr("NLA")];
                if segmented_bar(ui, "tl_view_tabs", &labels, &mut view_idx, 24.0) {
                    set_view_idx(app, view_idx);
                }

                hairline_vsep(ui, 20.0);

                if icon_button(
                    ui,
                    Some(Icon::Onion),
                    "",
                    app.prefs.onion.enabled,
                    sq,
                )
                .on_hover_text(tr("Show ghosts of earlier frames (warm) and later frames (cool) in the viewport"))
                .clicked()
                {
                    app.prefs.onion.enabled = !app.prefs.onion.enabled;
                }
                let onion_cfg = icon_button(ui, Some(Icon::Settings), "", false, sq)
                    .on_hover_text(tr("Onion skin settings"));
                egui::Popup::menu(&onion_cfg).show(|ui| crate::onion::settings_ui(app, ui));

                if icon_button(
                    ui,
                    Some(Icon::MotionPath),
                    "",
                    app.dope.paths,
                    sq,
                )
                .on_hover_text(tr("Show the path the selected objects follow in the viewport"))
                .clicked()
                {
                    app.dope.paths = !app.dope.paths;
                }

                hairline_vsep(ui, 20.0);

                // Center: vector transport + tabular frame + Key + Auto
                if icon_button(ui, Some(Icon::JumpStart), "", false, sq)
                    .on_hover_text(tr("Jump to Start"))
                    .clicked()
                {
                    Act::JumpStart.run(app, ui.ctx());
                }
                if icon_button(ui, Some(Icon::PrevKey), "", false, sq)
                    .on_hover_text(tr("Previous Keyframe"))
                    .clicked()
                {
                    app.jump_key(false);
                }
                if icon_button(
                    ui,
                    Some(if app.playing { Icon::Pause } else { Icon::Play }),
                    "",
                    app.playing,
                    Vec2::new(32.0, h),
                )
                .on_hover_text(tr("Play / Pause"))
                .clicked()
                {
                    app.playing = !app.playing;
                }
                if icon_button(ui, Some(Icon::NextKey), "", false, sq)
                    .on_hover_text(tr("Next Keyframe"))
                    .clicked()
                {
                    app.jump_key(true);
                }
                if icon_button(ui, Some(Icon::JumpEnd), "", false, sq)
                    .on_hover_text(tr("Jump to End"))
                    .clicked()
                {
                    Act::JumpEnd.run(app, ui.ctx());
                }

                hairline_vsep(ui, 20.0);

                ui.label(RichText::new(tr("Frame")).size(type_scale::META).color(t.ink_muted));
                let mut f = app.frame as i32;
                if ui
                    .add(
                        egui::DragValue::new(&mut f).update_while_editing(false)
                            .speed(0.3)
                            .fixed_decimals(0),
                    )
                    .changed()
                {
                    app.set_frame(f as f32);
                }

                hairline_vsep(ui, 20.0);

                let has_sel =
                    !app.selection.is_empty() && (app.mode == Mode::Object || app.mode == Mode::Pose);
                let key_resp = ui.add_enabled_ui(has_sel, |ui| {
                    icon_button(ui, Some(Icon::Diamond), tr("Key"), false, Vec2::new(0.0, h))
                });
                if has_sel {
                    let tip = if crate::ui::shell::is_touch_ui(ui.ctx()) {
                        tr("Insert Keyframe")
                    } else {
                        tr("Save the position, rotation and scale of the selection on this frame (I)")
                    };
                    if key_resp.inner.on_hover_text(tip).clicked() {
                        app.insert_key();
                    }
                }

                // Auto-key button with danger indicator when armed
                let (ak_rect, ak_resp) = ui.allocate_exact_size(sq, Sense::click());
                if ak_resp.clicked() {
                    app.auto_key = !app.auto_key;
                }
                if app.auto_key {
                    ui.painter()
                        .rect_filled(ak_rect, CornerRadius::same(radius::CTRL), t.bg_active);
                } else if ak_resp.hovered() {
                    ui.painter()
                        .rect_filled(ak_rect, CornerRadius::same(radius::CTRL), t.bg_hover);
                }
                icons::paint(
                    ui.painter(),
                    Rect::from_center_size(ak_rect.center(), Vec2::splat(15.0)),
                    Icon::Record,
                    if app.auto_key { t.danger } else { t.ink_secondary },
                );
                ak_resp.on_hover_text(tr("Auto Keying: every move adds a keyframe"));

                // Compact 1-click Easing / Interpolation chips when keys are selected.
                if has_active_keys_for_easing(app) {
                    hairline_vsep(ui, 20.0);
                    let cur_i = active_easing_interp(app);
                    for (interp, lbl) in [
                        (Interp::Linear, "Linear"),
                        (Interp::Bezier, "Smooth"),
                        (Interp::Constant, "Step"),
                    ] {
                        if icon_button(ui, None, tr(lbl), cur_i == interp, Vec2::new(0.0, h))
                            .on_hover_text(tr("Interpolation"))
                            .clicked()
                        {
                            apply_quick_easing(app, interp);
                        }
                    }
                }

                hairline_vsep(ui, 20.0);

                // Right overflow popover: Range, Speed, Interp, Voice, Sounds, Markers
                let more = dropdown_button(
                    ui,
                    Some(Icon::Sliders),
                    "",
                    app.scene.preview_range.is_some() || app.recorder.busy(),
                    false,
                    Vec2::new(38.0, h),
                )
                .on_hover_text(tr("Playback"));
                egui::Popup::menu(&more).show(|ui| playback_overflow_popup(app, ui, false, None));
            });
        });
    ui.add_space(2.0);
}

/// Mobile transport bar laid out like ATLAS 2.3:
/// play, previous/next key, key, view menu, auto-key, onion, frame, time, more ... hide.
fn compact_header(app: &mut App, ui: &mut egui::Ui, close_timeline: Option<&mut bool>) {
    let t = tokens::of(ui);
    let avail_w = ui.available_width();
    let ultra_narrow = avail_w < 500.0;
    let narrow = avail_w < 640.0;
    let btn_h = space::ROW_TOUCH;
    let mut req_close = false;
    let touch = crate::ui::shell::is_touch_ui(ui.ctx());

    ui.horizontal(|ui| {
        ui.spacing_mut().interact_size.y = btn_h;
        ui.spacing_mut().item_spacing.x = if ultra_narrow { 2.0 } else { 6.0 };

        // Big purple Play pill.
        let (pr, presp) = ui.allocate_exact_size(Vec2::new(if ultra_narrow { 56.0 } else { 70.0 }, btn_h + 2.0), Sense::click());
        let purple = Color32::from_rgb(0x7B, 0x2F, 0xD6);
        let fill = if presp.is_pointer_button_down_on() { purple.gamma_multiply(0.8) } else { purple };
        ui.painter().rect_filled(pr, CornerRadius::same(((btn_h + 2.0) * 0.5) as u8), fill);
        icons::paint(ui.painter(), Rect::from_center_size(pr.center(), Vec2::splat(20.0)), if app.playing { Icon::Pause } else { Icon::Play }, Color32::WHITE);
        if presp.on_hover_text(tr("Play / Pause")).clicked() {
            app.playing = !app.playing;
        }
        ui.add_space(4.0);

        if tl_button(ui, Icon::PrevKey, t.ink_primary, false).on_hover_text(tr("Previous Keyframe")).clicked() {
            app.jump_key(false);
        }
        if tl_button(ui, Icon::NextKey, t.ink_primary, false).on_hover_text(tr("Next Keyframe")).clicked() {
            app.jump_key(true);
        }

        let has_sel = !app.selection.is_empty() && (app.mode == Mode::Object || app.mode == Mode::Pose);
        let key_ink = if has_sel { Color32::from_rgb(0xE8, 0xB8, 0x6A) } else { Color32::from_rgb(0xE8, 0xB8, 0x6A).gamma_multiply(0.45) };
        if tl_button(ui, Icon::Diamond, key_ink, false).on_hover_text(tr("Insert Keyframe")).clicked() {
            if has_sel {
                app.insert_key();
            } else {
                app.toast(tr("Select an object and press ◆ to save a key here."));
            }
        }

        // Timeline / Dope Sheet / Curves / NLA.
        let cur_idx = active_view_idx(app);
        let mode_open = crate::ui::mobile_menu::is_open(ui.ctx(), crate::ui::mobile_menu::MenuKind::TimelineMode);
        let mode_btn = tl_button(ui, Icon::ChevronDown, t.ink_primary, mode_open).on_hover_text(tr("Timeline"));
        if touch {
            if mode_btn.clicked() {
                crate::ui::mobile_menu::toggle(ui.ctx(), crate::ui::mobile_menu::MenuKind::TimelineMode);
            }
        } else {
            egui::Popup::menu(&mode_btn).show(|ui| {
                ui.set_min_width(168.0);
                ui.spacing_mut().interact_size.y = space::ROW_TOUCH;
                for (i, (ic, lbl)) in [
                    (Icon::Timeline, "Timeline"),
                    (Icon::Grid, "Dope Sheet"),
                    (Icon::Curve, "Curves"),
                    (Icon::Sheet, "NLA"),
                ]
                .into_iter()
                .enumerate()
                {
                    if menu_row(ui, Some(ic), tr(lbl), "", cur_idx == i, true).clicked() {
                        set_view_idx(app, i);
                        ui.close();
                    }
                }
            });
        }

        // Auto-key: a white ring, red while it records.
        let rec_ink = if app.auto_key { t.danger } else { t.ink_primary };
        if tl_button(ui, Icon::Record, rec_ink, app.auto_key).on_hover_text(tr("Auto Keying: every move adds a keyframe")).clicked() {
            app.auto_key = !app.auto_key;
        }
        if !ultra_narrow {
            let on = app.prefs.onion.enabled;
            if tl_button(ui, Icon::Onion, if on { t.ink_primary } else { t.ink_muted }, on).on_hover_text(tr("Onion Skin")).clicked() {
                app.prefs.onion.enabled = !on;
            }
        }

        // Frame number in a dark box.
        let mut f = app.frame as i32;
        let fr = ui.scope(|ui| {
            let v = &mut ui.style_mut().visuals;
            v.widgets.inactive.weak_bg_fill = Color32::from_rgb(0x0E, 0x0F, 0x12);
            v.widgets.inactive.bg_fill = Color32::from_rgb(0x0E, 0x0F, 0x12);
            v.widgets.inactive.bg_stroke = Stroke::new(1.0, Color32::from_rgb(0x34, 0x37, 0x40));
            v.widgets.inactive.corner_radius = CornerRadius::same(10);
            v.widgets.hovered.corner_radius = CornerRadius::same(10);
            v.widgets.active.corner_radius = CornerRadius::same(10);
            ui.style_mut().override_font_id = Some(egui::FontId::proportional(16.0));
            ui.add_sized(Vec2::new(if narrow { 60.0 } else { 86.0 }, btn_h + 2.0), egui::DragValue::new(&mut f).update_while_editing(false).speed(0.3))
        });
        let _ = fr;
        if f != app.frame as i32 {
            app.set_frame(f as f32);
        }
        if !narrow {
            let fps = app.scene.fps.max(1) as f32;
            let now = (app.frame - app.scene.frame_start as f32).max(0.0) / fps;
            let len = (app.scene.frame_end - app.scene.frame_start).max(0) as f32 / fps;
            ui.add_space(6.0);
            ui.label(RichText::new(format!("{now:.1} / {len:.1} s")).size(16.0).color(t.ink_primary));
            ui.add_space(6.0);
        }

        let more_open = crate::ui::mobile_menu::is_open(ui.ctx(), crate::ui::mobile_menu::MenuKind::TimelineMore);
        let more_btn = tl_button(ui, Icon::More, t.ink_primary, more_open).on_hover_text(tr("More"));
        if touch {
            if more_btn.clicked() {
                crate::ui::mobile_menu::toggle(ui.ctx(), crate::ui::mobile_menu::MenuKind::TimelineMore);
            }
        } else {
            egui::Popup::menu(&more_btn).show(|ui| playback_overflow_popup(app, ui, true, Some(&mut req_close)));
        }

        if close_timeline.is_some() {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if tl_button(ui, Icon::ChevronDown, t.ink_primary, false).on_hover_text(tr("Hide the timeline")).clicked() {
                    req_close = true;
                }
            });
        }
    });
    if req_close {
        if let Some(flag) = close_timeline {
            *flag = true;
        }
    }
}

/// A flat transport button: just the icon, a soft fill while active.
fn tl_button(ui: &mut egui::Ui, icon: Icon, ink: Color32, active: bool) -> egui::Response {
    let t = tokens::of(ui);
    let (r, resp) = ui.allocate_exact_size(Vec2::new(40.0, space::ROW_TOUCH), Sense::click());
    if active || resp.is_pointer_button_down_on() || resp.hovered() {
        ui.painter().rect_filled(r, CornerRadius::same(10), if active { Color32::from_rgb(0x3C, 0x2A, 0x5C) } else { t.bg_hover });
    }
    let ink = if ui.is_enabled() { ink } else { ink.gamma_multiply(0.5) };
    icons::paint(ui.painter(), Rect::from_center_size(r.center(), Vec2::splat(20.0)), icon, ink);
    resp
}

pub(crate) fn playback_overflow_popup(
    app: &mut App,
    ui: &mut egui::Ui,
    compact: bool,
    close_flag: Option<&mut bool>,
) {
    let t = tokens::of(ui);
    ui.set_min_width(228.0);
    egui::ScrollArea::vertical()
        .max_height((ui.ctx().content_rect().height() - 100.0).max(160.0))
        .show(ui, |ui| {
            if compact {
                toggle_row(ui, tr("Onion Skin"), &mut app.prefs.onion.enabled);
                toggle_row(ui, tr("Motion Paths"), &mut app.dope.paths);
                let has_sel = !app.selection.is_empty()
                    && (app.mode == Mode::Object || app.mode == Mode::Pose);
                if menu_row(ui, Some(Icon::DiamondOutline), tr("Delete Keyframe"), "", false, has_sel)
                    .clicked()
                {
                    app.delete_key();
                    ui.close();
                }
                if menu_row(ui, Some(Icon::PrevKey), tr("Previous Keyframe"), "", false, true).clicked()
                {
                    app.jump_key(false);
                }
                if menu_row(ui, Some(Icon::NextKey), tr("Next Keyframe"), "", false, true).clicked() {
                    app.jump_key(true);
                }
                if menu_row(ui, Some(Icon::JumpEnd), tr("Jump to End"), "", false, true).clicked() {
                    Act::JumpEnd.run(app, ui.ctx());
                }
                hairline_sep(ui);
            } else {
                let has_sel = !app.selection.is_empty()
                    && (app.mode == Mode::Object || app.mode == Mode::Pose);
                if menu_row(ui, Some(Icon::DiamondOutline), tr("Delete Keyframe"), "Alt+I", false, has_sel)
                    .clicked()
                {
                    app.delete_key();
                    ui.close();
                }
                hairline_sep(ui);
            }

            // Start / End range
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Start")).color(t.ink_secondary));
                ui.add(egui::DragValue::new(&mut app.scene.frame_start).update_while_editing(false).range(-10000..=app.scene.frame_end));
                ui.label(RichText::new(tr("End")).color(t.ink_secondary));
                ui.add(egui::DragValue::new(&mut app.scene.frame_end).update_while_editing(false).range(app.scene.frame_start..=100000));
            });

            let mut prev_on = app.scene.preview_range.is_some();
            if toggle_row(ui, tr("Preview Range"), &mut prev_on).changed() {
                Act::TogglePreviewRange.run(app, ui.ctx());
            }
            if let Some([a, b]) = app.scene.preview_range.as_mut() {
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(a).update_while_editing(false).range(-10000..=100000).prefix(format!("{} ", tr("Start"))));
                    ui.add(egui::DragValue::new(b).update_while_editing(false).range(-10000..=100000).prefix(format!("{} ", tr("End"))));
                });
            }

            // Speed + Interpolation
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Speed")).color(t.ink_secondary));
                let cur = app.scene.play_speed;
                egui::ComboBox::from_id_salt("tl_play_speed")
                    .selected_text(format!("{cur}x"))
                    .width(68.0)
                    .show_ui(ui, |ui| {
                        for v in atlas_core::timeline::SPEEDS {
                            if ui.selectable_label((cur - v).abs() < 1e-3, format!("{v}x")).clicked() {
                                app.scene.play_speed = v;
                            }
                        }
                    });
            });

            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Interpolation")).color(t.ink_secondary));
                let cur_i = active_easing_interp(app);
                for (interp, lbl) in [
                    (Interp::Linear, "Linear"),
                    (Interp::Bezier, "Smooth"),
                    (Interp::Constant, "Step"),
                ] {
                    if ui.selectable_label(cur_i == interp, tr(lbl)).clicked() {
                        apply_quick_easing(app, interp);
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Curve")).color(t.ink_secondary));
                egui::ComboBox::from_id_salt("tl_interp")
                    .selected_text(tr(app.interp.name()))
                    .show_ui(ui, |ui| {
                        for i in Interp::ALL {
                            ui.selectable_value(&mut app.interp, i, tr(i.name()));
                        }
                    });
            });

            hairline_sep(ui);

            // Voice record, sounds, markers
            let rec = app.recorder.busy();
            let rec_lbl = if rec { tr("Stop Recording") } else { tr("Record Voice") };
            if menu_row(ui, Some(Icon::Record), rec_lbl, "", rec, true).clicked() {
                if rec {
                    Act::StopRecording.run(app, ui.ctx());
                } else {
                    Act::RecordVoice.run(app, ui.ctx());
                }
                ui.close();
            }

            let snd_count = app.scene.sounds.len();
            let snd_lbl = if snd_count == 0 {
                tr("Sounds").to_string()
            } else {
                format!("{} ({snd_count})", tr("Sounds"))
            };
            if menu_row(ui, Some(Icon::Audio), &snd_lbl, "", app.ui_state.sounds_open, true).clicked() {
                app.ui_state.sounds_open = true;
                ui.close();
            }

            crate::dopesheet::marker_menu(app, ui);

            if let Some(flag) = close_flag {
                hairline_sep(ui);
                if menu_row(ui, Some(Icon::Close), tr("Close"), "", false, true).clicked() {
                    *flag = true;
                    ui.close();
                }
            }
        });
}

fn track_area(app: &mut App, ui: &mut egui::Ui, compact: bool) {
    let t = tokens::of(ui);
    let rows: Vec<(String, Vec<f32>, Option<ObjId>)> = {
        let mut v = vec![(tr("Summary").to_string(), app.key_frames(), None)];
        if !compact {
            for id in app.selection.iter().take(6) {
                if let Some(o) = app.scene.get(*id) {
                    if !o.action.is_empty() {
                        v.push((o.name.clone(), o.action.key_frames(), Some(*id)));
                    }
                }
            }
        }
        v
    };
    let row_h = 16.0;
    let avail = ui.available_rect_before_wrap();
    let need = 28.0 + 18.0 + (rows.len() + app.scene.sounds.len()) as f32 * row_h;
    let h = if compact {
        avail.height().max(44.0)
    } else {
        need.max(avail.height() - 4.0).min(280.0)
    };
    if h < 20.0 {
        return;
    }
    let rect = Rect::from_min_size(
        avail.min + Vec2::new(2.0, 0.0),
        Vec2::new((avail.width() - 4.0).max(20.0), (h - 2.0).max(16.0)),
    );
    let resp = ui.allocate_rect(rect, Sense::click_and_drag());
    crate::dopesheet::mark_timeline_hover(app, ui.ctx(), resp.hovered() || resp.dragged());
    let painter = ui.painter_at(rect);
    paint_well(&painter, rect, radius::CTRL, &t, t.hairline);

    let (s, e) = (
        app.scene.frame_start as f32,
        app.scene.frame_end.max(app.scene.frame_start + 1) as f32,
    );
    let x_of = |f: f32| rect.min.x + 10.0 + (f - s) / (e - s) * (rect.width() - 20.0);
    let f_of = |x: f32| s + (x - rect.min.x - 10.0) / (rect.width() - 20.0) * (e - s);

    if let Some([a, b]) = app.scene.preview_range {
        let xa = x_of(a.min(b) as f32).clamp(rect.min.x, rect.max.x);
        let xb = x_of(a.max(b) as f32).clamp(rect.min.x, rect.max.x);
        painter.rect_filled(
            Rect::from_min_max(Pos2::new(xa, rect.min.y), Pos2::new(xb, rect.min.y + 16.0)),
            CornerRadius::ZERO,
            t.accent_subtle,
        );
    }

    let marker_busy = if !compact && rect.height() > 54.0 {
        let strip = Rect::from_min_max(Pos2::new(rect.min.x, rect.max.y - 18.0), rect.max);
        crate::dopesheet::marker_strip(app, &painter, &resp, strip, &x_of, &f_of)
    } else {
        false
    };

    // Ruler ticks (tabular monospace)
    let span = e - s;
    let step = [1, 2, 5, 10, 20, 50, 100, 200, 500, 1000]
        .into_iter()
        .find(|st| span / *st as f32 * 48.0 < rect.width())
        .unwrap_or(1000);
    let mut f = (s as i32 / step) * step;
    while f as f32 <= e {
        if f as f32 >= s {
            let x = x_of(f as f32);
            painter.line_segment(
                [Pos2::new(x, rect.min.y + 16.0), Pos2::new(x, rect.max.y)],
                Stroke::new(1.0, t.hairline),
            );
            painter.text(
                Pos2::new(x, rect.min.y + 2.0),
                Align2::CENTER_TOP,
                f.to_string(),
                FontId::monospace(type_scale::META),
                t.ink_muted,
            );
        }
        f += step;
    }

    // Keyframe rows
    let mouse = ui.ctx().pointer_latest_pos();
    let mut hovered_key: Option<(f32, Option<ObjId>)> = None;
    let bottom_limit = if !compact && rect.height() > 54.0 {
        rect.max.y - 22.0
    } else {
        rect.max.y - 6.0
    };
    for (ri, (name, keys, id)) in rows.iter().enumerate() {
        let y = if compact {
            (rect.min.y + 18.0 + rect.max.y) * 0.5
        } else {
            rect.min.y + 26.0 + ri as f32 * row_h
        };
        if y > bottom_limit {
            break;
        }
        if !compact && !(ri == 0 && (keys.is_empty() || rows.len() == 1)) {
            painter.text(
                Pos2::new(rect.min.x + 8.0, y),
                Align2::LEFT_CENTER,
                name,
                FontId::proportional(type_scale::META),
                t.ink_muted,
            );
        }
        for &k in keys {
            let shown = app
                .drag_key
                .filter(|(from, _)| (from - k).abs() < 0.5 && id.is_none())
                .map(|(_, to)| to)
                .unwrap_or(k);
            let p = Pos2::new(x_of(shown), y);
            let hot = mouse.is_some_and(|m| m.distance(p) < 7.0);
            if hot {
                hovered_key = Some((k, *id));
            }
            let on = (k - app.frame).abs() < 0.5;
            let col = if hot {
                t.ink_primary
            } else if on {
                t.accent
            } else {
                t.accent.gamma_multiply(0.75)
            };
            let r = 5.0;
            painter.add(Shape::convex_polygon(
                vec![
                    p + Vec2::new(0.0, -r),
                    p + Vec2::new(r, 0.0),
                    p + Vec2::new(0.0, r),
                    p + Vec2::new(-r, 0.0),
                ],
                col,
                Stroke::new(1.0, t.bg_deep),
            ));
        }
    }

    // Sound bars (desktop / non-compact when space allows)
    if !compact {
        let snd_col = t.ok;
        for (si, clip) in app.scene.sounds.iter().enumerate() {
            let y = rect.min.y + 26.0 + (rows.len() + si) as f32 * row_h;
            if y > bottom_limit {
                break;
            }
            let x0 = x_of(clip.start as f32).clamp(rect.min.x + 8.0, rect.max.x - 8.0);
            let (x1, known) = match app.audio.duration(clip) {
                Some(d) => (
                    x_of(clip.end_frame(app.scene.fps, d) as f32)
                        .clamp(rect.min.x + 8.0, rect.max.x - 8.0),
                    true,
                ),
                None => (rect.max.x - 8.0, false),
            };
            let bar = Rect::from_min_max(
                Pos2::new(x0, y - 6.0),
                Pos2::new(x1.max(x0 + 8.0), y + 6.0),
            );
            painter.rect_filled(
                bar,
                CornerRadius::same(radius::KEYCAP),
                if known {
                    snd_col.gamma_multiply(0.35)
                } else {
                    snd_col.gamma_multiply(0.18)
                },
            );
            painter.rect_stroke(
                bar,
                CornerRadius::same(radius::KEYCAP),
                Stroke::new(1.0, snd_col),
                StrokeKind::Inside,
            );
            let ic_r = Rect::from_center_size(Pos2::new(x0 + 8.0, y), Vec2::splat(10.0));
            icons::paint(&painter, ic_r, Icon::Audio, t.ink_primary);
            painter.text(
                Pos2::new((x0 + 16.0).min(rect.max.x - 40.0), y),
                Align2::LEFT_CENTER,
                clip.short_name(),
                FontId::proportional(type_scale::META),
                t.ink_primary,
            );
        }
    }

    // Empty track: say how to add the first key (as ATLAS 2.3 does).
    if compact && rows.iter().all(|(_, keys, _)| keys.is_empty()) && app.selection.is_empty() {
        painter.text(
            Pos2::new(rect.min.x + 12.0, (rect.min.y + 18.0 + rect.max.y) * 0.5),
            Align2::LEFT_CENTER,
            tr("Select an object and press ◆ to save a key here."),
            FontId::proportional(14.0),
            t.ink_muted,
        );
    }

    // Playhead in the ATLAS purple (clamped inside rect so frame 1 is never clipped)
    let head_col = Color32::from_rgb(0x9B, 0x5C, 0xF6);
    let px = x_of(app.frame).clamp(rect.min.x + 2.0, rect.max.x - 2.0);
    painter.line_segment(
        [Pos2::new(px, rect.min.y), Pos2::new(px, rect.max.y)],
        Stroke::new(2.0, head_col),
    );
    let head_w = 34.0;
    let half_w = head_w * 0.5;
    let head_cx = px.clamp(rect.left() + half_w + 2.0, rect.right() - half_w - 2.0);
    let head = Rect::from_center_size(Pos2::new(head_cx, rect.min.y + 8.5), Vec2::new(head_w, 15.0));
    painter.rect_filled(head, CornerRadius::same(radius::KEYCAP), head_col);
    let head_ink = Color32::WHITE;
    painter.text(
        head.center(),
        Align2::CENTER_CENTER,
        (app.frame as i32).to_string(),
        FontId::monospace(type_scale::META),
        head_ink,
    );

    // Interaction: drag summary keyframe or scrub current frame
    if resp.drag_started() && !marker_busy {
        if let Some((k, None)) = hovered_key {
            app.drag_key = Some((k, k));
        }
    }
    if let Some(m) = mouse {
        if let Some((from, _)) = app.drag_key {
            if resp.dragged() {
                app.drag_key = Some((from, f_of(m.x).round()));
            } else {
                let to = f_of(m.x).round();
                app.drag_key = None;
                if (to - from).abs() >= 0.5 {
                    let ids: Vec<ObjId> = if app.selection.is_empty() {
                        app.scene.objects.iter().map(|o| o.id).collect()
                    } else {
                        app.selection.clone()
                    };
                    for id in ids {
                        if let Some(o) = app.scene.get_mut(id) {
                            o.action.move_frame(from, to);
                        }
                    }
                    app.label("Move Keyframe");
                    app.set_frame(to);
                }
            }
        } else if (resp.dragged() || resp.clicked()) && !marker_busy {
            app.set_frame(f_of(m.x).round().clamp(s, e));
        }
    }
    if resp.secondary_clicked() {
        if let Some((k, _)) = hovered_key {
            app.set_frame(k);
            app.delete_key();
        }
    }
    if !crate::ui::shell::is_touch_ui(ui.ctx()) {
        resp.on_hover_text(tr("Click or drag to scrub frame - drag a diamond to move - right-click a diamond to delete"));
    }
}
