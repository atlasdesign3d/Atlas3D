//! Owner-signature tactile elastic rubber-band scrubbers, aligned Vec3 inputs,
//! and single-capsule expanding edge touch rails.
//! Preserves 100% of closed-form `Spring` snap-back, `tanh` overscroll stretch,
//! Shift `0.1x` fine precision, click-to-type numeric entry, and double-click `2x` unlock.

use crate::ui::icons::{self, Icon};
use crate::ui::primitives::{
    float_shadow, paint_key_diamond, paint_recessed_well, paint_top_edge_line, paint_well,
};
use crate::ui::spring::Spring;
use crate::ui::tokens::{self, radius, space, type_scale};
use atlas_core::glam::Vec3;
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Key, Mesh, Pos2, Rect, Response, Sense, Shape,
    Stroke, StrokeKind, Vec2,
};

// ------------------------------------------------------------------ touch behaviour shared by the scrubbers

/// Phones and tablets: a plain tap must never pop the on-screen keyboard
/// (a tap while scrolling a panel did); typing a number takes a long press.
fn wants_typing(ui: &egui::Ui, resp: &Response, moved: bool) -> bool {
    if crate::ui::shell::is_touch_ui(ui.ctx()) {
        resp.long_touched() && !moved
    } else {
        resp.clicked() && !moved && !resp.double_clicked()
    }
}

/// When a typed number is applied: Enter, or a tap / click outside the box.
/// Losing focus alone does not apply it on a touch screen, because the
/// keyboard opening or closing can take the focus away before the user is
/// done (the value used to change by itself).
fn typing_outcome(ui: &egui::Ui, r: &Response, edit_rect: Rect) -> (bool, bool) {
    if ui.input(|i| i.key_pressed(Key::Enter)) {
        return (true, false);
    }
    if ui.input(|i| i.key_pressed(Key::Escape)) {
        return (false, true);
    }
    let pressed_outside = ui.input(|i| {
        i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !edit_rect.expand(4.0).contains(p))
    });
    if pressed_outside {
        return (true, false);
    }
    if !crate::ui::shell::is_touch_ui(ui.ctx()) && r.lost_focus() {
        return (true, false);
    }
    (false, false)
}

/// Touch: a drag changes the value only once it clearly goes sideways
/// (`horizontal`) or up-down (`!horizontal`); a swipe the other way is a
/// scroll of the panel, not a change.
fn touch_drag_allowed(ui: &egui::Ui, resp: &Response, horizontal: bool) -> bool {
    if !crate::ui::shell::is_touch_ui(ui.ctx()) {
        return true;
    }
    let tot = resp.total_drag_delta().unwrap_or_default();
    if tot.length() < 10.0 {
        return false;
    }
    if horizontal { tot.x.abs() > tot.y.abs() * 1.3 } else { tot.y.abs() > tot.x.abs() * 1.3 }
}

/// Finer control on touch: a finger moves more than a mouse for the same intent.
fn touch_gain(ui: &egui::Ui) -> f32 {
    if crate::ui::shell::is_touch_ui(ui.ctx()) { 0.4 } else { 1.0 }
}

// ------------------------------------------------------------------ elastic horizontal scrubber

#[derive(Clone)]
struct ScrubState {
    sx: Spring,
    sy: Spring,
    tx: Spring,
    raw: f32,
    dragging: bool,
    moved: bool,
    unlocked: bool,
    editing: Option<String>,
}

impl Default for ScrubState {
    fn default() -> Self {
        Self {
            sx: Spring::new(1.0, 460.0, 32.0),
            sy: Spring::new(1.0, 460.0, 32.0),
            tx: Spring::new(0.0, 460.0, 32.0),
            raw: 0.0,
            dragging: false,
            moved: false,
            unlocked: false,
            editing: None,
        }
    }
}

/// Tactile horizontal scrubber with `tanh`-damped elastic overscroll stretch,
/// Shift `0.1x` fine precision, click-to-type exact numeric entry, and
/// double-click `2x` soft range unlock.
#[allow(clippy::too_many_arguments)]
pub fn elastic_scrub(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    label: &str,
    value: &mut f32,
    min: f32,
    max: f32,
    step: f32,
    suffix: &str,
    keyed: bool,
) -> Response {
    elastic_scrub_w(ui, id_salt, label, value, min, max, step, suffix, keyed, None)
}

/// Same as [`elastic_scrub`] with an optional explicit width.
#[allow(clippy::too_many_arguments)]
pub fn elastic_scrub_w(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    label: &str,
    value: &mut f32,
    min: f32,
    max: f32,
    step: f32,
    suffix: &str,
    keyed: bool,
    desired_w: Option<f32>,
) -> Response {
    let t = tokens::of(ui);
    let h = tokens::row_height(ui);
    let w = desired_w.unwrap_or_else(|| {
        if ui.layout().main_dir().is_horizontal() {
            ui.available_width().clamp(110.0, 220.0)
        } else {
            ui.available_width().max(110.0)
        }
    });
    let id = ui.make_persistent_id(id_salt);
    let dt = ui.input(|i| i.unstable_dt).clamp(1.0 / 240.0, 0.05);

    let mut st = ui.data_mut(|d| d.get_temp::<ScrubState>(id)).unwrap_or_default();
    let hi_max = if st.unlocked { max + (max - min).abs().max(1.0) } else { max };
    let span = (hi_max - min).max(1e-5);

    // Inline numeric edit mode (activated on clean click without drag)
    if let Some(mut buf) = st.editing.take() {
        let mut committed = false;
        let mut cancelled = false;
        let (rect, _) = ui.allocate_exact_size(Vec2::new(w, h), Sense::hover());
        paint_well(ui.painter(), rect, radius::CTRL, &t, t.accent);
        let edit_rect = rect.shrink2(Vec2::new(6.0, 3.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(edit_rect));
        let r = child.add(
            egui::TextEdit::singleline(&mut buf)
                .font(FontId::monospace(type_scale::META))
                .desired_width(edit_rect.width())
                .frame(egui::Frame::NONE),
        );
        crate::ui::primitives::keep_focus(&r);
        let (c, x) = typing_outcome(ui, &r, edit_rect);
        committed = committed || c;
        cancelled = cancelled || x;
        let mut out_resp = r;
        if committed {
            if let Ok(parsed) = buf.trim().parse::<f32>() {
                let next = parsed.clamp(min, hi_max);
                if (*value - next).abs() > 1e-6 {
                    *value = next;
                    out_resp.mark_changed();
                }
            }
        } else if !cancelled {
            st.editing = Some(buf);
        }
        ui.data_mut(|d| d.insert_temp(id, st));
        return out_resp;
    }

    let (base_rect, mut resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click_and_drag());
    if resp.hovered() || st.dragging {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
    let shift = ui.input(|i| i.modifiers.shift);

    if resp.double_clicked() {
        st.unlocked = !st.unlocked;
        st.editing = None;
    } else if resp.drag_started() {
        st.dragging = true;
        st.moved = false;
        st.raw = *value;
    }

    if resp.dragged() && touch_drag_allowed(ui, &resp, true) {
        let dx = resp.drag_delta().x;
        if dx.abs() > 0.1 {
            st.moved = true;
        }
        let mult = if shift { 0.1 } else { 1.0 } * touch_gain(ui);
        let px_span = (w * 0.85).max(110.0);
        st.raw += (dx / px_span) * span * mult;

        // Elastic rubber-band stretch past min/max
        let over = if st.raw > hi_max {
            (st.raw - hi_max) / span
        } else if st.raw < min {
            (st.raw - min) / span
        } else {
            0.0
        };
        if over.abs() > 1e-4 {
            let d = (over.abs() * 2.5).tanh();
            st.sx.t = 1.0 + d * 0.052;
            st.sy.t = 1.0 - d * 0.068;
            st.tx.t = over.signum() * d * 6.5;
        } else {
            st.sx.t = 1.0;
            st.sy.t = 1.0;
            st.tx.t = 0.0;
        }

        let stp = if shift { (step * 0.1).max(1e-4) } else { step.max(1e-4) };
        let snapped = ((st.raw.clamp(min, hi_max) / stp).round() * stp).clamp(min, hi_max);
        if (*value - snapped).abs() > 1e-6 {
            *value = snapped;
            resp.mark_changed();
        }
    }

    if resp.drag_stopped() {
        st.dragging = false;
        st.sx.t = 1.0;
        st.sy.t = 1.0;
        st.tx.t = 0.0;
    } else if wants_typing(ui, &resp, st.moved) {
        st.editing = Some(format!("{:.3}", *value).trim_end_matches('0').trim_end_matches('.').to_string());
    }

    // Keyboard stepping when focused
    if resp.has_focus() {
        let dir = if ui.input(|i| i.key_pressed(Key::ArrowRight) || i.key_pressed(Key::ArrowUp)) {
            1.0
        } else if ui.input(|i| i.key_pressed(Key::ArrowLeft) || i.key_pressed(Key::ArrowDown)) {
            -1.0
        } else {
            0.0
        };
        if dir != 0.0 {
            let stp = if shift { step * 0.2 } else { step };
            let next = (*value + dir * stp).clamp(min, hi_max);
            if (*value - next).abs() > 1e-6 {
                *value = next;
                resp.mark_changed();
            }
        }
    }

    // Step springs analytically (0% idle CPU once settled)
    let moving = st.sx.step(dt) | st.sy.step(dt) | st.tx.step(dt);
    if moving {
        ui.ctx().request_repaint();
    }

    // Compute stretched visual rectangle
    let center = base_rect.center() + Vec2::new(st.tx.v, 0.0);
    let size = Vec2::new(base_rect.width() * st.sx.v, base_rect.height() * st.sy.v);
    let draw_rect = Rect::from_center_size(center, size);

    let border = if st.unlocked {
        t.warn
    } else if st.dragging || resp.has_focus() {
        t.accent
    } else if resp.hovered() {
        t.accent_edge
    } else {
        t.hairline
    };
    paint_well(ui.painter(), draw_rect, radius::CTRL, &t, border);

    // Recessed track + whisper translucent fill + crisp bottom gauge bar + specular meniscus cap
    let frac = ((*value - min) / span).clamp(0.0, 1.0);
    let accent_col = if st.unlocked { t.warn } else { t.accent };
    if frac > 0.005 {
        let inner = draw_rect.shrink(1.0);
        let wash_w = (inner.width() * frac).max(2.0);
        let wash_rect = Rect::from_min_size(inner.min, Vec2::new(wash_w, inner.height()));
        let wash_clip = ui.painter().with_clip_rect(wash_rect);
        wash_clip.rect_filled(
            inner,
            CornerRadius::same(radius::CTRL.saturating_sub(1)),
            accent_col.gamma_multiply(if t.dark { 0.11 } else { 0.09 }),
        );
    }
    let trk = Rect::from_min_max(
        Pos2::new(draw_rect.left() + 6.0, draw_rect.bottom() - 4.5),
        Pos2::new(draw_rect.right() - 6.0, draw_rect.bottom() - 2.0),
    );
    ui.painter().rect_filled(trk, CornerRadius::same(1), t.track);
    let fill_w = (trk.width() * frac).max(if frac > 0.0 { 2.0 } else { 0.0 });
    if fill_w > 0.0 {
        let fill_rect = Rect::from_min_size(trk.min, Vec2::new(fill_w, trk.height()));
        ui.painter().rect_filled(fill_rect, CornerRadius::same(1), accent_col);
        // Luminous specular meniscus cap at the leading edge of the lavender gauge bar
        let cap_x = (fill_rect.right() - 1.0).max(fill_rect.left());
        let cap_col = if t.dark {
            Color32::from_rgba_premultiplied(238, 234, 255, 220)
        } else {
            Color32::from_rgba_premultiplied(255, 255, 255, 210)
        };
        ui.painter().line_segment(
            [Pos2::new(cap_x, fill_rect.top()), Pos2::new(cap_x, fill_rect.bottom())],
            Stroke::new(1.5, cap_col),
        );
    }

    // Keyframe diamond (optional) + 13px BODY sentence-case label left + 12px META mono value right
    let mut text_x = draw_rect.left() + space::SM;
    let text_y = draw_rect.center().y - 1.0;
    if keyed {
        paint_key_diamond(ui.painter(), Pos2::new(text_x + 3.0, text_y), t.accent);
        text_x += 11.0;
    }
    let val_txt = format_scrub_value(*value, step, suffix);
    let val_galley = ui.painter().layout_no_wrap(val_txt, FontId::monospace(type_scale::META), t.ink_primary);
    let val_x = draw_rect.right() - space::SM - val_galley.size().x;
    let label_max_x = (val_x - space::XS).max(text_x);

    let label_clip = ui.painter().with_clip_rect(Rect::from_min_max(
        Pos2::new(text_x, draw_rect.top()),
        Pos2::new(label_max_x, draw_rect.bottom()),
    ));
    label_clip.text(
        Pos2::new(text_x, text_y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(type_scale::BODY),
        t.ink_secondary,
    );
    ui.painter().galley(
        Pos2::new(val_x, text_y - val_galley.size().y * 0.5),
        val_galley,
        t.ink_primary,
    );

    ui.data_mut(|d| d.insert_temp(id, st));
    resp
}

fn format_scrub_value(value: f32, step: f32, suffix: &str) -> String {
    if step >= 1.0 {
        format!("{:.0}{suffix}", value.round())
    } else if step >= 0.1 {
        format!("{:.1}{suffix}", value)
    } else if step >= 0.005 {
        format!("{:.2}{suffix}", value)
    } else {
        format!("{:.3}{suffix}", value)
    }
}

/// Unsigned `u32` elastic scrubber.
#[allow(clippy::too_many_arguments)]
pub fn elastic_scrub_u32(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    label: &str,
    value: &mut u32,
    min: u32,
    max: u32,
    suffix: &str,
) -> Response {
    let mut f = *value as f32;
    let mut resp = elastic_scrub(ui, id_salt, label, &mut f, min as f32, max as f32, 1.0, suffix, false);
    let next = (f.round().max(0.0) as u32).clamp(min, max);
    if next != *value {
        *value = next;
        resp.mark_changed();
    }
    resp
}

/// Unsigned `usize` elastic scrubber.
#[allow(clippy::too_many_arguments)]
pub fn elastic_scrub_usize(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    label: &str,
    value: &mut usize,
    min: usize,
    max: usize,
    suffix: &str,
) -> Response {
    let mut f = *value as f32;
    let mut resp = elastic_scrub(ui, id_salt, label, &mut f, min as f32, max as f32, 1.0, suffix, false);
    let next = (f.round().max(0.0) as usize).clamp(min, max);
    if next != *value {
        *value = next;
        resp.mark_changed();
    }
    resp
}

// ------------------------------------------------------------------ aligned elastic Vec3 row

#[derive(Clone, Default)]
struct AxisCellState {
    dragging: bool,
    moved: bool,
    raw: f32,
    editing: Option<String>,
}

/// Compact 3-column X/Y/Z scrub row with axis-tinted ticks (`ax_x`, `ax_y`, `ax_z`),
/// drag-to-scrub (Shift `0.1x` fine), and click-to-type exact entry.
/// Falls back to a clean stacked layout on ultra-narrow mobile panes (`< 185px`).
pub fn elastic_vec3(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    value: &mut Vec3,
    speed: f32,
    suffix: &str,
    desired_w: Option<f32>,
) -> bool {
    let t = tokens::of(ui);
    let total_w = desired_w.unwrap_or_else(|| ui.available_width()).max(120.0);
    let gap = space::XS;
    let id = ui.make_persistent_id(id_salt);
    let axes = [("X", t.ax_x), ("Y", t.ax_y), ("Z", t.ax_z)];
    let mut changed = false;

    if total_w < 185.0 {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = gap;
            for (i, (ax, col)) in axes.into_iter().enumerate() {
                changed |= axis_scrub_cell(ui, id.with(i), ax, col, &mut value[i], speed, suffix, total_w);
            }
        });
    } else {
        let cell_w = ((total_w - gap * 2.0) / 3.0).max(52.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (i, (ax, col)) in axes.into_iter().enumerate() {
                changed |= axis_scrub_cell(ui, id.with(i), ax, col, &mut value[i], speed, suffix, cell_w);
            }
        });
    }
    changed
}

#[allow(clippy::too_many_arguments)]
fn axis_scrub_cell(
    ui: &mut egui::Ui,
    id: egui::Id,
    axis_label: &str,
    axis_color: egui::Color32,
    value: &mut f32,
    speed: f32,
    suffix: &str,
    w: f32,
) -> bool {
    let t = tokens::of(ui);
    let h = tokens::row_height(ui);
    let mut st = ui.data_mut(|d| d.get_temp::<AxisCellState>(id)).unwrap_or_default();
    let mut changed = false;

    if let Some(mut buf) = st.editing.take() {
        let mut committed = false;
        let mut cancelled = false;
        let (rect, _) = ui.allocate_exact_size(Vec2::new(w, h), Sense::hover());
        paint_well(ui.painter(), rect, radius::CTRL, &t, t.accent);
        let edit_rect = rect.shrink2(Vec2::new(5.0, 3.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(edit_rect));
        let r = child.add(
            egui::TextEdit::singleline(&mut buf)
                .font(FontId::monospace(type_scale::META))
                .desired_width(edit_rect.width())
                .frame(egui::Frame::NONE),
        );
        crate::ui::primitives::keep_focus(&r);
        let (c, x) = typing_outcome(ui, &r, edit_rect);
        committed = committed || c;
        cancelled = cancelled || x;
        if committed {
            if let Ok(parsed) = buf.trim().parse::<f32>() {
                if parsed.is_finite() && (*value - parsed).abs() > 1e-6 {
                    *value = parsed;
                    changed = true;
                }
            }
        } else if !cancelled {
            st.editing = Some(buf);
        }
        ui.data_mut(|d| d.insert_temp(id, st));
        return changed;
    }

    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click_and_drag());
    if resp.hovered() || st.dragging {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
    let shift = ui.input(|i| i.modifiers.shift);

    if resp.drag_started() {
        st.dragging = true;
        st.moved = false;
        st.raw = *value;
    }
    if resp.dragged() && touch_drag_allowed(ui, &resp, true) {
        let dx = resp.drag_delta().x;
        if dx.abs() > 0.1 {
            st.moved = true;
        }
        let mult = if shift { 0.1 } else { 1.0 } * touch_gain(ui);
        st.raw += dx * speed.max(1e-4) * mult;
        let quant = if speed >= 0.5 { 0.1 } else { 0.001 };
        let next = (st.raw / quant).round() * quant;
        if (*value - next).abs() > 1e-6 {
            *value = next;
            changed = true;
        }
    }
    if resp.drag_stopped() {
        st.dragging = false;
    } else if wants_typing(ui, &resp, st.moved) {
        st.editing = Some(format!("{:.3}", *value).trim_end_matches('0').trim_end_matches('.').to_string());
    }

    if resp.has_focus() {
        let dir = if ui.input(|i| i.key_pressed(Key::ArrowRight) || i.key_pressed(Key::ArrowUp)) {
            1.0
        } else if ui.input(|i| i.key_pressed(Key::ArrowLeft) || i.key_pressed(Key::ArrowDown)) {
            -1.0
        } else {
            0.0
        };
        if dir != 0.0 {
            let stp = if shift { speed * 0.2 } else { speed };
            *value += dir * stp;
            changed = true;
        }
    }

    let border = if st.dragging || resp.has_focus() {
        t.accent
    } else if resp.hovered() {
        t.accent_edge
    } else {
        t.hairline
    };
    paint_well(ui.painter(), rect, radius::CTRL, &t, border);

    // 2px left-edge axis color tick + compact axis letter
    let tick = Rect::from_min_max(
        Pos2::new(rect.left() + 3.0, rect.top() + 5.0),
        Pos2::new(rect.left() + 5.0, rect.bottom() - 5.0),
    );
    ui.painter().rect_filled(tick, CornerRadius::same(1), axis_color);
    ui.painter().text(
        Pos2::new(rect.left() + 8.5, rect.center().y),
        Align2::LEFT_CENTER,
        axis_label,
        FontId::monospace(type_scale::META),
        axis_color,
    );

    let trimmed_suffix = suffix.trim();
    let num_txt = if speed >= 0.5 {
        format!("{:.1}{trimmed_suffix}", *value)
    } else {
        format!("{:.2}{trimmed_suffix}", *value)
    };
    let val_clip = ui.painter().with_clip_rect(Rect::from_min_max(
        Pos2::new(rect.left() + 18.0, rect.top()),
        Pos2::new(rect.right() - 4.0, rect.bottom()),
    ));
    val_clip.text(
        Pos2::new(rect.right() - 5.0, rect.center().y),
        Align2::RIGHT_CENTER,
        num_txt,
        FontId::monospace(type_scale::META),
        t.ink_primary,
    );

    ui.data_mut(|d| d.insert_temp(id, st));
    changed
}

// ------------------------------------------------------------------ Apple Control Center liquid vertical rail

#[derive(Clone)]
struct RailState {
    w: Spring,
    h: Spring,
    sx: Spring,
    sy: Spring,
    ty: Spring,
    fill: Spring,
    raw: f32,
    start_x: f32,
    dragging: bool,
    moved: bool,
    fine: bool,
    editing: Option<String>,
}

impl RailState {
    fn new(base_w: f32, base_h: f32, fill0: f32) -> Self {
        Self {
            w: Spring::new(base_w, 420.0, 35.0),
            h: Spring::new(base_h, 420.0, 35.0),
            sx: Spring::new(1.0, 440.0, 34.0),
            sy: Spring::new(1.0, 440.0, 34.0),
            ty: Spring::new(0.0, 440.0, 34.0),
            fill: Spring::new(fill0, 480.0, 38.0),
            raw: 0.0,
            start_x: 0.0,
            dragging: false,
            moved: false,
            fine: false,
            editing: None,
        }
    }
}

pub struct ElasticRailOut {
    pub response: Response,
    pub dragging: bool,
    pub fine: bool,
    /// Suggested vertical dodge (in points) for a neighboring rail.
    pub dodge_request: f32,
    /// Active drag/hover callout anchor right beside the expanded capsule.
    pub callout_anchor: Pos2,
}

fn srgb_rel_lum(c: Color32) -> f32 {
    let ch = |u: u8| {
        let v = f32::from(u) / 255.0;
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * ch(c.r()) + 0.7152 * ch(c.g()) + 0.0722 * ch(c.b())
}

fn lerp_rgb(a: Color32, b: Color32, t: f32) -> Color32 {
    let u = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| -> u8 {
        (f32::from(x) + (f32::from(y) - f32::from(x)) * u).round().clamp(0.0, 255.0) as u8
    };
    Color32::from_rgba_premultiplied(
        mix(a.r(), b.r()),
        mix(a.g(), b.g()),
        mix(a.b(), b.b()),
        mix(a.a(), b.a()),
    )
}

/// Exact horizontal inset from the left/right edge of a rounded capsule `inner` at coordinate `y`.
fn capsule_inset_x(inner: Rect, r: f32, y: f32) -> f32 {
    if y < inner.top() + r {
        let dy = (inner.top() + r) - y;
        r - (r * r - dy * dy).max(0.0).sqrt()
    } else if y > inner.bottom() - r {
        let dy = y - (inner.bottom() - r);
        r - (r * r - dy * dy).max(0.0).sqrt()
    } else {
        0.0
    }
}

/// Paint a smooth vertical gradient liquid fill clipped mathematically to the rounded
/// capsule profile, plus a crisp 1.5px luminous specular meniscus line across the top surface.
fn paint_capsule_liquid(
    painter: &egui::Painter,
    inner: Rect,
    r: f32,
    liquid_top: f32,
    col_top: Color32,
    col_bot: Color32,
    meniscus_col: Color32,
) {
    let y0 = liquid_top.clamp(inner.top(), inner.bottom());
    let y1 = inner.bottom();
    let span = (y1 - y0).max(0.0);
    if span < 1.0 {
        return;
    }

    // Build sorted sample rows covering top corner arc (if reached), middle body, and bottom corner arc.
    let mut ys = Vec::with_capacity(28);
    ys.push(y0);
    let top_arc_end = inner.top() + r;
    if y0 < top_arc_end {
        let steps = 8;
        for i in 1..=steps {
            let yy = y0 + (top_arc_end.min(y1) - y0) * (i as f32 / steps as f32);
            ys.push(yy);
        }
    }
    let bot_arc_start = (inner.bottom() - r).max(y0);
    if bot_arc_start > *ys.last().unwrap_or(&y0) + 1.0 {
        let mid_steps = 4;
        let start = *ys.last().unwrap_or(&y0);
        for i in 1..=mid_steps {
            ys.push(start + (bot_arc_start - start) * (i as f32 / mid_steps as f32));
        }
    }
    let bot_start = *ys.last().unwrap_or(&y0);
    let bot_steps = 10;
    for i in 1..=bot_steps {
        ys.push(bot_start + (y1 - bot_start) * (i as f32 / bot_steps as f32));
    }

    let mut mesh = Mesh::default();
    for &y in &ys {
        let dx = capsule_inset_x(inner, r, y);
        let lx = inner.left() + dx;
        let rx = (inner.right() - dx).max(lx);
        let u = ((y - y0) / span).clamp(0.0, 1.0);
        let col = lerp_rgb(col_top, col_bot, u);
        mesh.colored_vertex(Pos2::new(lx, y), col);
        mesh.colored_vertex(Pos2::new(rx, y), col);
    }
    for i in 0..ys.len().saturating_sub(1) {
        let a = (i * 2) as u32;
        mesh.add_triangle(a, a + 1, a + 2);
        mesh.add_triangle(a + 1, a + 3, a + 2);
    }
    painter.add(Shape::mesh(mesh));

    // Crisp 1.5px luminous specular meniscus across the top surface of the liquid.
    let dx_top = capsule_inset_x(inner, r, y0 + 0.75);
    let ml = inner.left() + dx_top + 0.8;
    let mr = inner.right() - dx_top - 0.8;
    if mr - ml > 3.0 {
        painter.line_segment(
            [Pos2::new(ml, y0 + 0.75), Pos2::new(mr, y0 + 0.75)],
            Stroke::new(1.5, meniscus_col),
        );
    }
}

/// Authentic Apple Control Center Volume-bar stretchy liquid capsule:
/// - Resting: `52x124pt` (`16pt` radius) or compact `46x96pt` (`14pt` radius)
/// - Full-width smooth vertical gradient liquid fill clipped to the rounded capsule + `1.5px` specular meniscus
/// - Active drag widen/stretch + `tanh` overscroll squash-and-stretch + analytical `Spring` snap-back
/// - Double-tap reset to `default_value`, clean click-to-type numeric entry, and luminance-aware ink contrast.
#[allow(clippy::too_many_arguments, dead_code)]
pub fn elastic_touch_rail_with_icon(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    icon: Icon,
    label: &str,
    value: &mut f32,
    min: f32,
    max: f32,
    step: f32,
    default_value: f32,
    perceptual: bool,
    suffix: &str,
    compact_landscape: bool,
    external_dodge_y: f32,
    receded: bool,
) -> ElasticRailOut {
    elastic_touch_rail_with_height(
        ui,
        id_salt,
        icon,
        label,
        value,
        min,
        max,
        step,
        default_value,
        perceptual,
        suffix,
        compact_landscape,
        None,
        external_dodge_y,
        receded,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn elastic_touch_rail_with_height(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    icon: Icon,
    label: &str,
    value: &mut f32,
    min: f32,
    max: f32,
    step: f32,
    default_value: f32,
    perceptual: bool,
    suffix: &str,
    compact_landscape: bool,
    height_override: Option<f32>,
    external_dodge_y: f32,
    receded: bool,
) -> ElasticRailOut {
    let t = tokens::of(ui);
    let base_w = if compact_landscape { 46.0 } else { 52.0 };
    let default_h = if compact_landscape { 96.0 } else { 124.0 };
    let base_h = height_override.map_or(default_h, |h| h.clamp(60.0, default_h));
    let exp_w = if compact_landscape { 52.0 } else { 58.0 };
    let exp_h = (base_h + if compact_landscape { 10.0 } else { 16.0 }).min(default_h + 16.0);
    let caption_h = if compact_landscape { 14.0 } else { 16.0 };
    let dodge_mag = if compact_landscape { 10.0 } else { 20.0 };
    let cr_u8 = if compact_landscape { radius::RAIL_COMPACT } else { radius::CAPSULE };
    let span = (max - min).max(1e-5);
    let to_norm = |v: f32| -> f32 {
        let u = ((v - min) / span).clamp(0.0, 1.0);
        if perceptual { u.sqrt() } else { u }
    };
    let from_norm = |u: f32| -> f32 {
        let c = u.clamp(0.0, 1.0);
        min + (if perceptual { c * c } else { c }) * span
    };
    let id = ui.make_persistent_id(id_salt);
    let dt = ui.input(|i| i.unstable_dt).clamp(1.0 / 240.0, 0.05);

    let mut st = ui
        .data_mut(|d| d.get_temp::<RailState>(id))
        .unwrap_or_else(|| RailState::new(base_w, base_h, to_norm(*value)));

    let (slot, mut resp) = ui.allocate_exact_size(
        Vec2::new(base_w, base_h + caption_h),
        Sense::click_and_drag(),
    );
    let capsule_slot = Rect::from_min_size(slot.min, Vec2::new(base_w, base_h));

    // Inline click-to-type numeric entry popover anchored cleanly beside the capsule.
    if let Some(mut buf) = st.editing.take() {
        let mut committed = false;
        let mut cancelled = false;
        let edit_id = id.with("rail_edit_input");
        let pop_pos = Pos2::new(capsule_slot.right() + 10.0, capsule_slot.center().y - 16.0);
        egui::Area::new(id.with("rail_edit_area"))
            .fixed_pos(pop_pos)
            .order(egui::Order::Tooltip)
            .show(ui.ctx(), |ui| {
                crate::ui::primitives::popup_frame(&t, radius::CARD, egui::Margin::symmetric(8, 5))
                    .stroke(Stroke::new(1.0, t.accent))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(label)
                                    .size(type_scale::META)
                                    .color(t.ink_secondary),
                            );
                            let r = ui.add(
                                egui::TextEdit::singleline(&mut buf)
                                    .id(edit_id)
                                    .font(FontId::monospace(type_scale::META))
                                    .desired_width(64.0),
                            );
                            crate::ui::primitives::keep_focus(&r);
                            let (c, x) = typing_outcome(ui, &r, r.rect.expand(40.0));
                            committed = committed || c;
                            cancelled = cancelled || x;
                        });
                    });
            });
        if committed {
            if let Ok(parsed) = buf.trim().parse::<f32>() {
                let next = parsed.clamp(min, max);
                if (*value - next).abs() > 1e-6 {
                    *value = next;
                    resp.mark_changed();
                }
            }
        } else if !cancelled {
            st.editing = Some(buf);
        }
    }

    if resp.hovered() || st.dragging {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
    }

    if resp.double_clicked() {
        let reset = default_value.clamp(min, max);
        st.editing = None;
        if (*value - reset).abs() > 1e-6 {
            *value = reset;
            resp.mark_changed();
        }
    } else if resp.drag_started() {
        st.dragging = true;
        st.moved = false;
        st.fine = false;
        st.editing = None;
        st.raw = to_norm(*value);
        st.start_x = resp.interact_pointer_pos().map_or(capsule_slot.center().x, |p| p.x);
        st.w.t = exp_w;
        st.h.t = exp_h;
    }

    if resp.dragged() {
        let dy = resp.drag_delta().y;
        if dy.abs() > 0.2 {
            st.moved = true;
        }
        let px = resp.interact_pointer_pos().map_or(st.start_x, |p| p.x);
        let shift = ui.input(|i| i.modifiers.shift);
        st.fine = (px - st.start_x) > 34.0 || shift;
        let mult = if st.fine { 0.1 } else { 1.0 };
        let drag_span = (base_h * 1.15).max(96.0);
        st.raw += (-dy / drag_span) * mult;

        let over = if st.raw > 1.0 {
            st.raw - 1.0
        } else if st.raw < 0.0 {
            st.raw
        } else {
            0.0
        };
        if over.abs() > 1e-4 {
            let d = (over.abs() * 2.6).tanh();
            // Authentic Apple Control Center squash-and-stretch past 0% / 100%
            st.sy.t = 1.0 + d * 0.11;
            st.sx.t = 1.0 - d * 0.065;
            st.ty.t = -over.signum() * d * 9.0;
        } else {
            st.sy.t = 1.0;
            st.sx.t = 1.0;
            st.ty.t = 0.0;
        }

        let stp = if st.fine { (step * 0.1).max(1e-4) } else { step.max(1e-4) };
        let mapped = from_norm(st.raw);
        let snapped = ((mapped / stp).round() * stp).clamp(min, max);
        if (*value - snapped).abs() > 1e-6 {
            *value = snapped;
            resp.mark_changed();
        }
    }

    if resp.drag_stopped() {
        st.dragging = false;
        st.fine = false;
        st.w.t = base_w;
        st.h.t = base_h;
        st.sx.t = if receded { 0.94 } else { 1.0 };
        st.sy.t = if receded { 0.94 } else { 1.0 };
        st.ty.t = external_dodge_y;
    } else if wants_typing(ui, &resp, st.moved) {
        st.editing = Some(
            format!("{:.3}", *value)
                .trim_end_matches('0')
                .trim_end_matches('.')
                .to_string(),
        );
    } else if !st.dragging {
        st.w.t = base_w;
        st.h.t = base_h;
        st.sx.t = if receded { 0.94 } else { 1.0 };
        st.sy.t = if receded { 0.94 } else { 1.0 };
        st.ty.t = external_dodge_y;
    }

    st.fill.t = to_norm(*value);
    let moving = st.w.step(dt)
        | st.h.step(dt)
        | st.sx.step(dt)
        | st.sy.step(dt)
        | st.ty.step(dt)
        | st.fill.step(dt);
    if moving {
        ui.ctx().request_repaint();
    }

    // Left-anchored stretchy capsule so it stays inside the viewport safe margin.
    let w = st.w.v * st.sx.v;
    let h = st.h.v * st.sy.v;
    let cy = capsule_slot.center().y + st.ty.v;
    let rect = Rect::from_min_size(Pos2::new(capsule_slot.left(), cy - h * 0.5), Vec2::new(w, h));
    let cr = CornerRadius::same(cr_u8);
    let border = if st.dragging {
        t.accent
    } else if resp.hovered() {
        t.accent_edge
    } else {
        t.hairline
    };

    // 1. Soft grounded floating shadow + sunken dark/stone recessed capsule well
    ui.painter().add(float_shadow(&t).as_shape(rect, cr));
    let well_fill = if t.dark {
        t.bg_well
    } else {
        Color32::from_rgb(0xDC, 0xE0, 0xEC)
    };
    paint_recessed_well(ui.painter(), rect, cr, well_fill, Color32::TRANSPARENT, &t);

    // 2. Full-width bottom-up smooth vertical gradient liquid clipped to the rounded capsule
    let inner = rect.shrink(1.5);
    let inner_r = (f32::from(cr_u8) - 1.5).max(2.0);
    let fill_frac = st.fill.v.clamp(0.0, 1.0);
    let (mut col_top, mut col_bot) = if t.dark {
        if st.dragging {
            (Color32::from_rgb(0xC6, 0xBA, 0xFC), Color32::from_rgb(0x6A, 0x52, 0xE8))
        } else {
            (Color32::from_rgb(0xB8, 0xA9, 0xFA), Color32::from_rgb(0x5E, 0x46, 0xDA))
        }
    } else if st.dragging {
        (Color32::from_rgb(0x96, 0x80, 0xFA), Color32::from_rgb(0x5B, 0x42, 0xD6))
    } else {
        (Color32::from_rgb(0x88, 0x73, 0xF2), Color32::from_rgb(0x4E, 0x35, 0xC4))
    };
    let mut meniscus_col = if t.dark {
        Color32::from_rgba_premultiplied(238, 232, 255, 224)
    } else {
        Color32::from_rgba_premultiplied(248, 246, 255, 232)
    };
    if receded {
        col_top = col_top.gamma_multiply(0.38);
        col_bot = col_bot.gamma_multiply(0.38);
        meniscus_col = meniscus_col.gamma_multiply(0.38);
    }

    let has_liquid = fill_frac > 0.005;
    let liquid_top = if has_liquid {
        (inner.bottom() - (inner.height() * fill_frac).max(4.0)).clamp(inner.top(), inner.bottom())
    } else {
        inner.bottom()
    };
    let icon_y = rect.bottom() - if compact_landscape { 25.0 } else { 30.0 };
    let val_y = rect.bottom() - if compact_landscape { 11.0 } else { 13.5 };
    if has_liquid {
        let crosses_text = (liquid_top - val_y).abs() < 6.5 || (liquid_top - icon_y).abs() < 13.0;
        let eff_meniscus = if crosses_text {
            meniscus_col.gamma_multiply(0.22)
        } else {
            meniscus_col
        };
        paint_capsule_liquid(
            ui.painter(),
            inner,
            inner_r,
            liquid_top,
            col_top,
            col_bot,
            eff_meniscus,
        );
    }

    // 3. Machined outer specular top lip + crisp outer border over the capsule shell
    paint_top_edge_line(
        ui.painter(),
        rect,
        cr_u8,
        cr_u8,
        1.5,
        t.shine_top.gamma_multiply(if t.dark { 0.85 } else { 0.92 }),
    );
    ui.painter()
        .rect_stroke(rect, cr, Stroke::new(1.0, border), StrokeKind::Inside);

    // 4. Luminance-aware crisp vector icon + compact tabular readout anchored in lower capsule
    let ink_for_band = |y: f32, half_h: f32| -> Color32 {
        if has_liquid && (y - half_h) >= liquid_top {
            let u = ((y - liquid_top) / (inner.bottom() - liquid_top).max(1.0)).clamp(0.0, 1.0);
            let bg = lerp_rgb(col_top, col_bot, u);
            if srgb_rel_lum(bg) > 0.28 {
                Color32::from_rgb(0x0B, 0x0C, 0x12)
            } else {
                Color32::from_rgb(0xF8, 0xF9, 0xFD)
            }
        } else if has_liquid && (y + half_h) > liquid_top + 2.0 {
            if srgb_rel_lum(col_top) > 0.28 {
                Color32::from_rgb(0x0B, 0x0C, 0x12)
            } else {
                Color32::from_rgb(0xF8, 0xF9, 0xFD)
            }
        } else if t.dark {
            Color32::from_rgb(0xF4, 0xF5, 0xFA)
        } else {
            t.ink_primary
        }
    };

    let ic_sz = if compact_landscape { 13.5 } else { 15.0 };
    let ic_rect = Rect::from_center_size(Pos2::new(rect.center().x, icon_y), Vec2::splat(ic_sz));
    icons::paint(ui.painter(), ic_rect, icon, ink_for_band(icon_y, ic_sz * 0.45));

    let compact_suffix = suffix.trim();
    let val_txt = format_scrub_value(*value, step, compact_suffix);
    let max_val_w = (rect.width() - 8.0).max(20.0);
    let val_ink = ink_for_band(val_y, 5.0);
    let mut val_size = if compact_landscape { 10.0 } else { 11.0 };
    let mut val_galley = ui.painter().layout_no_wrap(
        val_txt.clone(),
        FontId::monospace(val_size),
        val_ink,
    );
    if val_galley.size().x > max_val_w {
        val_size = 9.5;
        val_galley = ui.painter().layout_no_wrap(
            val_txt.clone(),
            FontId::monospace(val_size),
            val_ink,
        );
    }
    let val_pos = Pos2::new(
        rect.center().x - val_galley.size().x * 0.5,
        val_y - val_galley.size().y * 0.5,
    );
    // The liquid edge right on the number made it unreadable («1.0x»
    // half purple, half dark): it then sits on a small dark chip.
    if has_liquid && (liquid_top - val_y).abs() < 9.0 {
        let chip = Rect::from_min_size(val_pos, val_galley.size()).expand2(Vec2::new(4.0, 1.5));
        ui.painter().rect_filled(chip, CornerRadius::same(5), Color32::from_rgba_unmultiplied(0x0B, 0x0C, 0x12, 200));
        let white = Color32::from_rgb(0xF4, 0xF5, 0xFA);
        let g = ui.painter().layout_no_wrap(val_txt.clone(), FontId::monospace(val_size), white);
        ui.painter().galley(val_pos, g, white);
    } else if srgb_rel_lum(val_ink) > 0.5 && has_liquid && (liquid_top - val_y).abs() < 8.0 {
        let sh_galley = ui.painter().layout_no_wrap(
            val_txt,
            FontId::monospace(val_size),
            Color32::from_rgba_premultiplied(0, 0, 0, 110),
        );
        ui.painter().galley(
            val_pos + Vec2::new(0.0, 1.0),
            sh_galley,
            Color32::from_rgba_premultiplied(0, 0, 0, 110),
        );
    }
    if !(has_liquid && (liquid_top - val_y).abs() < 9.0) {
        ui.painter().galley(val_pos, val_galley, val_ink);
    }

    // 5. Whisper-clean non-clipping micro-caption below the capsule (never overlaps viewport mesh)
    let cap_galley = ui.painter().layout_no_wrap(
        label.to_string(),
        FontId::proportional(10.5),
        t.ink_secondary,
    );
    let cap_cx = (rect.center().x).max(slot.left() + cap_galley.size().x * 0.5);
    let cap_pos = Pos2::new(cap_cx - cap_galley.size().x * 0.5, rect.bottom() + 2.5);
    let cap_bg = Rect::from_min_size(
        cap_pos - Vec2::new(4.0, 1.0),
        cap_galley.size() + Vec2::new(8.0, 2.0),
    );
    ui.painter().rect_filled(
        cap_bg,
        CornerRadius::same(radius::KEYCAP),
        t.bg_panel.gamma_multiply(if t.dark { 0.72 } else { 0.84 }),
    );
    ui.painter().galley(cap_pos, cap_galley, t.ink_secondary);

    let dragging = st.dragging;
    let fine = st.fine;
    let callout_anchor = Pos2::new(rect.right() + 12.0, rect.center().y);
    ui.data_mut(|d| d.insert_temp(id, st));
    ElasticRailOut {
        response: resp,
        dragging,
        fine,
        dodge_request: if dragging { dodge_mag } else { 0.0 },
        callout_anchor,
    }
}
