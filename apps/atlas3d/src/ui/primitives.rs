//! Quiet-chrome egui 0.37 UI primitives (zero double-bordered beveled cages,
//! strict 4px grid, 3-step typography, and >= 44pt touch compliance).

use crate::ui::icons::{self, Icon};
use crate::ui::spring::Spring;
use crate::ui::tokens::{self, radius, space, type_scale, Tokens};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Margin, Pos2, Rect, Response, Sense, Shape,
    Stroke, StrokeKind, Vec2,
};

// ------------------------------------------------------------------ machined depth helpers

/// Curved 1px specular/inset highlight along the top edge, following the upper
/// portion of rounded top-left and top-right corners without bleeding down side walls.
pub fn paint_top_edge_line(
    painter: &egui::Painter,
    rect: Rect,
    r_nw: u8,
    r_ne: u8,
    y_inset: f32,
    color: Color32,
) {
    if color == Color32::TRANSPARENT || rect.width() < 6.0 || rect.height() < 6.0 {
        return;
    }
    let left = rect.left() + 1.0;
    let right = rect.right() - 1.0;
    let top = rect.top() + y_inset;
    let max_r = ((right - left) * 0.45).min((rect.height() - y_inset * 2.0).max(0.0) * 0.48);
    let rl = ((r_nw as f32) - 1.0).clamp(0.0, max_r);
    let rr = ((r_ne as f32) - 1.0).clamp(0.0, max_r);

    let mut pts = Vec::with_capacity(8);
    if rl >= 2.5 {
        let cx = left + rl;
        let cy = top + rl;
        for deg in [-132.0_f32, -118.0, -104.0, -90.0] {
            let a = deg.to_radians();
            pts.push(Pos2::new(cx + rl * a.cos(), cy + rl * a.sin()));
        }
    } else {
        pts.push(Pos2::new(left + rl.max(1.0), top));
    }

    if rr >= 2.5 {
        let cx = right - rr;
        let cy = top + rr;
        for deg in [-90.0_f32, -76.0, -62.0, -48.0] {
            let a = deg.to_radians();
            pts.push(Pos2::new(cx + rr * a.cos(), cy + rr * a.sin()));
        }
    } else {
        pts.push(Pos2::new(right - rr.max(1.0), top));
    }

    painter.add(Shape::line(pts, Stroke::new(1.0, color)));
}

/// Curved 1px chamfer/rim catchlight along the bottom edge inside the corner radius.
pub fn paint_bottom_edge_line(
    painter: &egui::Painter,
    rect: Rect,
    r_sw: u8,
    r_se: u8,
    y_inset: f32,
    color: Color32,
) {
    if color == Color32::TRANSPARENT || rect.width() < 6.0 || rect.height() < 6.0 {
        return;
    }
    let left = rect.left() + 1.0;
    let right = rect.right() - 1.0;
    let bot = rect.bottom() - y_inset;
    let max_r = ((right - left) * 0.45).min((rect.height() - y_inset * 2.0).max(0.0) * 0.48);
    let rl = ((r_sw as f32) - 1.0).clamp(0.0, max_r);
    let rr = ((r_se as f32) - 1.0).clamp(0.0, max_r);

    let mut pts = Vec::with_capacity(8);
    if rl >= 2.5 {
        let cx = left + rl;
        let cy = bot - rl;
        for deg in [132.0_f32, 118.0, 104.0, 90.0] {
            let a = deg.to_radians();
            pts.push(Pos2::new(cx + rl * a.cos(), cy + rl * a.sin()));
        }
    } else {
        pts.push(Pos2::new(left + rl.max(1.0), bot));
    }

    if rr >= 2.5 {
        let cx = right - rr;
        let cy = bot - rr;
        for deg in [90.0_f32, 76.0, 62.0, 48.0] {
            let a = deg.to_radians();
            pts.push(Pos2::new(cx + rr * a.cos(), cy + rr * a.sin()));
        }
    } else {
        pts.push(Pos2::new(right - rr.max(1.0), bot));
    }

    painter.add(Shape::line(pts, Stroke::new(1.0, color)));
}

/// Paint a machined raised surface: optional grounded floating drop shadow, opaque fill,
/// 1px curved top specular shine, subtle 1px bottom edge chamfer, and crisp outer hairline.
pub fn paint_machined_surface(
    painter: &egui::Painter,
    rect: Rect,
    corner_r: CornerRadius,
    fill: Color32,
    stroke: Color32,
    floating: bool,
    t: &Tokens,
) {
    if floating {
        let shadow = egui::Shadow {
            offset: [0, if t.dark { 6 } else { 4 }],
            blur: if t.dark { 18 } else { 14 },
            spread: 0,
            color: t.float_shadow_color,
        };
        painter.add(shadow.as_shape(rect, corner_r));
    }
    painter.rect_filled(rect, corner_r, fill);
    paint_top_edge_line(painter, rect, corner_r.nw, corner_r.ne, 1.5, t.shine_top);
    paint_bottom_edge_line(painter, rect, corner_r.sw, corner_r.se, 1.5, t.chamfer_bottom);
    if stroke != Color32::TRANSPARENT {
        painter.rect_stroke(rect, corner_r, Stroke::new(1.0, stroke), StrokeKind::Inside);
    }
}

/// Paint a recessed sunken well: sunken fill, crisp top recessed inner shadow,
/// subtle bottom rim catchlight, and hairline outer border.
pub fn paint_recessed_well(
    painter: &egui::Painter,
    rect: Rect,
    corner_r: CornerRadius,
    fill: Color32,
    stroke: Color32,
    t: &Tokens,
) {
    painter.rect_filled(rect, corner_r, fill);
    paint_top_edge_line(painter, rect, corner_r.nw, corner_r.ne, 1.5, t.well_inset_top);
    if rect.height() >= 18.0 {
        paint_top_edge_line(
            painter,
            rect,
            corner_r.nw,
            corner_r.ne,
            2.5,
            t.well_inset_top.gamma_multiply(0.45),
        );
    }
    paint_bottom_edge_line(painter, rect, corner_r.sw, corner_r.se, 1.5, t.well_rim_bottom);
    if stroke != Color32::TRANSPARENT {
        painter.rect_stroke(rect, corner_r, Stroke::new(1.0, stroke), StrokeKind::Inside);
    }
}

// ------------------------------------------------------------------ frames & surfaces

/// Grounded drop shadow for floating capsules, menus, and rails.
pub fn float_shadow(t: &Tokens) -> egui::Shadow {
    egui::Shadow {
        offset: [0, if t.dark { 6 } else { 4 }],
        blur: if t.dark { 18 } else { 14 },
        spread: 0,
        color: t.float_shadow_color,
    }
}

/// Single-hairline opaque elevated popup / menu frame with grounded soft shadow.
pub fn popup_frame(t: &Tokens, corner_r: u8, margin: Margin) -> egui::Frame {
    egui::Frame::NONE
        .fill(t.bg_elevated)
        .stroke(Stroke::new(1.0, t.hairline))
        .corner_radius(CornerRadius::same(corner_r))
        .shadow(float_shadow(t))
        .inner_margin(margin)
}

/// Quiet elevated card container (used for modifier and constraint cards).
pub fn card_frame(t: &Tokens) -> egui::Frame {
    egui::Frame::NONE
        .fill(t.bg_elevated)
        .stroke(Stroke::new(1.0, t.hairline))
        .corner_radius(CornerRadius::same(radius::CARD))
        .inner_margin(Margin::same(space::SM as i8))
}

/// Show a machined elevated card (`card_frame` + curved 1px top specular shine + bottom chamfer).
pub fn show_card<R>(
    ui: &mut egui::Ui,
    t: &Tokens,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<R> {
    let ir = card_frame(t).show(ui, add_contents);
    let r = ir.response.rect;
    paint_top_edge_line(ui.painter(), r, radius::CARD, radius::CARD, 1.5, t.shine_top);
    paint_bottom_edge_line(ui.painter(), r, radius::CARD, radius::CARD, 1.5, t.chamfer_bottom);
    ir
}

/// Paint a recessed well (`bg_well` + top inner shadow + bottom rim + 1px inside border).
pub fn paint_well(painter: &egui::Painter, rect: Rect, corner_r: u8, t: &Tokens, border: Color32) {
    paint_recessed_well(painter, rect, CornerRadius::same(corner_r), t.bg_well, border, t);
}

/// Paint a quiet 1px hairline horizontal divider with 4px vertical rhythm.
pub fn hairline_sep(ui: &mut egui::Ui) {
    let t = tokens::of(ui);
    let w = ui.available_width().max(16.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, space::SM), Sense::hover());
    let y = rect.center().y.round() + 0.5;
    ui.painter().line_segment(
        [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
        Stroke::new(1.0, t.hairline),
    );
}

/// Paint a rotated 6px keyframe diamond at `center`.
pub fn paint_key_diamond(painter: &egui::Painter, center: Pos2, color: Color32) {
    let d = 3.2;
    painter.add(Shape::convex_polygon(
        vec![
            Pos2::new(center.x, center.y - d),
            Pos2::new(center.x + d, center.y),
            Pos2::new(center.x, center.y + d),
            Pos2::new(center.x - d, center.y),
        ],
        color,
        Stroke::NONE,
    ));
}

// ------------------------------------------------------------------ buttons

/// Borderless ghost icon/label button: transparent when inactive, subtle `bg_hover`
/// on hover, and machined `bg_active` + `accent` icon when active.
pub fn icon_button(
    ui: &mut egui::Ui,
    icon: Option<Icon>,
    label: &str,
    active: bool,
    min_size: Vec2,
) -> Response {
    icon_button_r(ui, icon, label, active, min_size, radius::CTRL)
}

/// Same as [`icon_button`] with an explicit corner radius (e.g. `radius::CAPSULE_IN`
/// inside 4px-padded `16pt` floating mobile capsules for exact concentric geometry).
pub fn icon_button_r(
    ui: &mut egui::Ui,
    icon: Option<Icon>,
    label: &str,
    active: bool,
    min_size: Vec2,
    corner_r: u8,
) -> Response {
    let t = tokens::of(ui);
    let has_text = !label.is_empty();
    let pad_x = if has_text { space::SM } else { 0.0 };
    let icon_w = if icon.is_some() { 16.0 } else { 0.0 };
    let gap = if icon.is_some() && has_text { space::SM } else { 0.0 };
    let font = if active {
        tokens::font_semibold(type_scale::BODY)
    } else {
        FontId::proportional(type_scale::BODY)
    };
    let galley = if has_text {
        Some(ui.painter().layout_no_wrap(label.to_string(), font, t.ink_primary))
    } else {
        None
    };
    let text_w = galley.as_ref().map_or(0.0, |g| g.size().x);
    let w = (pad_x * 2.0 + icon_w + gap + text_w).max(min_size.x);
    let h = min_size.y.max(space::ROW_DESKTOP);

    let enabled = ui.is_enabled();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    let hovered = enabled && resp.hovered();
    let cr = CornerRadius::same(corner_r);

    if active && enabled {
        let edge = if icon.is_none() { t.accent_edge } else { t.hairline };
        paint_machined_surface(ui.painter(), rect, cr, t.bg_active, edge, false, &t);
    } else if hovered {
        ui.painter().rect_filled(rect, cr, t.bg_hover);
    }
    if resp.has_focus() {
        ui.painter().rect_stroke(rect, cr, Stroke::new(1.0, t.accent), StrokeKind::Inside);
    }

    let fg = if !enabled {
        t.ink_muted.gamma_multiply(0.62)
    } else if active && icon.is_none() {
        t.accent
    } else if active || hovered {
        t.ink_primary
    } else {
        t.ink_secondary
    };
    let content_w = icon_w + gap + text_w;
    let mut x = rect.center().x - content_w * 0.5;
    if let Some(ic) = icon {
        let ic_rect = Rect::from_center_size(Pos2::new(x + icon_w * 0.5, rect.center().y), Vec2::splat(16.0));
        let ic_col = if active && enabled { t.accent } else { fg };
        icons::paint(ui.painter(), ic_rect, ic, ic_col);
        x += icon_w + gap;
    }
    if let Some(g) = galley {
        ui.painter().galley(Pos2::new(x, rect.center().y - g.size().y * 0.5), g, fg);
    }
    resp
}

/// Quiet tab icon button for the Inspector strip: ghost inactive, machined `bg_active` +
/// `accent` icon + 2px bottom accent bar when active.
pub fn tab_icon_button(ui: &mut egui::Ui, icon: Icon, active: bool, min_size: Vec2) -> Response {
    let t = tokens::of(ui);
    let enabled = ui.is_enabled();
    let (rect, resp) = ui.allocate_exact_size(min_size, Sense::click());
    let hovered = enabled && resp.hovered();
    let cr = CornerRadius::same(radius::CTRL);

    if active && enabled {
        paint_machined_surface(ui.painter(), rect, cr, t.bg_active, t.hairline, false, &t);
        let bar = Rect::from_min_max(
            Pos2::new(rect.left() + 8.0, rect.bottom() - 2.0),
            Pos2::new(rect.right() - 8.0, rect.bottom()),
        );
        ui.painter().rect_filled(bar, CornerRadius::same(1), t.accent);
    } else if hovered {
        ui.painter().rect_filled(rect, cr, t.bg_hover);
    }

    let ic_col = if !enabled {
        t.ink_muted.gamma_multiply(0.62)
    } else if active {
        t.accent
    } else if hovered {
        t.ink_primary
    } else {
        t.ink_secondary
    };
    let ic_rect = Rect::from_center_size(rect.center(), Vec2::splat(16.0));
    icons::paint(ui.painter(), ic_rect, icon, ic_col);
    resp
}

/// Machined secondary action button (`bg_elevated` + top specular shine + 1px `hairline`).
pub fn secondary_button(
    ui: &mut egui::Ui,
    icon: Option<Icon>,
    label: &str,
    min_size: Vec2,
) -> Response {
    let t = tokens::of(ui);
    let has_text = !label.is_empty();
    let pad_x = if has_text { space::SM + 2.0 } else { 0.0 };
    let icon_w = if icon.is_some() { 15.0 } else { 0.0 };
    let gap = if icon.is_some() && has_text { 6.0 } else { 0.0 };
    let font = FontId::proportional(type_scale::BODY);
    let galley = if has_text {
        Some(ui.painter().layout_no_wrap(label.to_string(), font, t.ink_primary))
    } else {
        None
    };
    let text_w = galley.as_ref().map_or(0.0, |g| g.size().x);
    let w = (pad_x * 2.0 + icon_w + gap + text_w).max(min_size.x);
    let h = min_size.y.max(tokens::row_height(ui));

    let enabled = ui.is_enabled();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    let hovered = enabled && resp.hovered();
    let cr = CornerRadius::same(radius::CTRL);

    let border = if hovered || resp.has_focus() {
        t.accent_edge
    } else {
        t.hairline
    };
    if !enabled {
        paint_recessed_well(ui.painter(), rect, cr, t.bg_well, t.hairline, &t);
    } else if resp.is_pointer_button_down_on() {
        paint_recessed_well(ui.painter(), rect, cr, t.bg_active, border, &t);
    } else {
        let fill = if hovered { t.bg_hover } else { t.bg_elevated };
        paint_machined_surface(ui.painter(), rect, cr, fill, border, false, &t);
    }

    let fg = if !enabled {
        t.ink_muted.gamma_multiply(0.62)
    } else {
        t.ink_primary
    };
    let ic_fg = if !enabled {
        t.ink_muted.gamma_multiply(0.62)
    } else if hovered {
        t.ink_primary
    } else {
        t.ink_secondary
    };
    let content_w = icon_w + gap + text_w;
    let mut x = rect.center().x - content_w * 0.5;
    if let Some(ic) = icon {
        let ic_rect = Rect::from_center_size(Pos2::new(x + icon_w * 0.5, rect.center().y), Vec2::splat(15.0));
        icons::paint(ui.painter(), ic_rect, ic, ic_fg);
        x += icon_w + gap;
    }
    if let Some(g) = galley {
        ui.painter().galley(Pos2::new(x, rect.center().y - g.size().y * 0.5), g, fg);
    }
    resp
}

/// High-contrast primary CTA (`cta_bg` / `cta_ink`, SemiBold, machined top bevel).
pub fn primary_cta(
    ui: &mut egui::Ui,
    icon: Option<Icon>,
    label: &str,
    min_size: Vec2,
) -> Response {
    primary_cta_r(ui, icon, label, min_size, radius::CTRL)
}

/// Same as [`primary_cta`] with an explicit corner radius (e.g. `radius::CAPSULE_IN` in mobile docks).
pub fn primary_cta_r(
    ui: &mut egui::Ui,
    icon: Option<Icon>,
    label: &str,
    min_size: Vec2,
    corner_r: u8,
) -> Response {
    let t = tokens::of(ui);
    let has_text = !label.is_empty();
    let pad_x = if has_text { space::MD } else { 0.0 };
    let icon_w = if icon.is_some() { 15.0 } else { 0.0 };
    let gap = if icon.is_some() && has_text { 6.0 } else { 0.0 };
    let font = tokens::font_semibold(type_scale::BODY);
    let galley = if has_text {
        Some(ui.painter().layout_no_wrap(label.to_string(), font, t.cta_ink))
    } else {
        None
    };
    let text_w = galley.as_ref().map_or(0.0, |g| g.size().x);
    let w = (pad_x * 2.0 + icon_w + gap + text_w).max(min_size.x);
    let h = min_size.y.max(tokens::row_height(ui));

    let enabled = ui.is_enabled();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    let hovered = enabled && resp.hovered();
    let cr = CornerRadius::same(corner_r);

    let fill = if !enabled {
        t.bg_well
    } else if hovered {
        t.cta_bg.gamma_multiply(0.92)
    } else {
        t.cta_bg
    };
    ui.painter().rect_filled(rect, cr, fill);
    if enabled {
        let top_lip = if t.dark {
            Color32::from_rgba_premultiplied(255, 255, 255, 200)
        } else {
            Color32::from_rgba_premultiplied(46, 46, 46, 46)
        };
        paint_top_edge_line(ui.painter(), rect, cr.nw, cr.ne, 1.2, top_lip);
        paint_bottom_edge_line(ui.painter(), rect, cr.sw, cr.se, 1.2, t.chamfer_bottom);
    } else {
        ui.painter().rect_stroke(rect, cr, Stroke::new(1.0, t.hairline), StrokeKind::Inside);
    }

    let fg = if enabled { t.cta_ink } else { t.ink_muted };
    let content_w = icon_w + gap + text_w;
    let mut x = rect.center().x - content_w * 0.5;
    if let Some(ic) = icon {
        let ic_rect = Rect::from_center_size(Pos2::new(x + icon_w * 0.5, rect.center().y), Vec2::splat(15.0));
        icons::paint(ui.painter(), ic_rect, ic, fg);
        x += icon_w + gap;
    }
    if let Some(g) = galley {
        ui.painter().galley(Pos2::new(x, rect.center().y - g.size().y * 0.5), g, fg);
    }
    resp
}

// ------------------------------------------------------------------ segmented bar

#[derive(Clone, Copy)]
struct SegmentedState {
    x: Spring,
    w: Spring,
    init: bool,
}

impl Default for SegmentedState {
    fn default() -> Self {
        Self {
            x: Spring::new(0.0, 480.0, 38.0),
            w: Spring::new(0.0, 480.0, 38.0),
            init: false,
        }
    }
}

enum SegmentedLayout {
    Intrinsic { min_btn: f32 },
    EqualFill,
    Proportional { avail_w: f32 },
}

/// Analytical-spring sliding segmented bar inside a single `bg_deep` well
/// (`radius::CARD = 8`, sliding `bg_elevated` thumb `radius::CTRL = 6`).
pub fn segmented_bar(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    labels: &[&str],
    selected: &mut usize,
    min_h: f32,
) -> bool {
    segmented_bar_core(
        ui,
        id_salt,
        labels,
        None,
        selected,
        min_h,
        SegmentedLayout::Intrinsic { min_btn: 48.0 },
        radius::CARD,
        radius::CTRL,
        2.0,
        false,
    )
}

/// Same as [`segmented_bar`], stretched evenly across `ui.available_width()`.
pub fn segmented_bar_full(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    labels: &[&str],
    selected: &mut usize,
    min_h: f32,
) -> bool {
    segmented_bar_core(
        ui,
        id_salt,
        labels,
        None,
        selected,
        min_h,
        SegmentedLayout::EqualFill,
        radius::CARD,
        radius::CTRL,
        2.0,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn segmented_bar_core(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    labels: &[&str],
    enabled: Option<&[bool]>,
    selected: &mut usize,
    min_h: f32,
    layout: SegmentedLayout,
    outer_r: u8,
    inner_r: u8,
    pad: f32,
    thumb_accent_edge: bool,
) -> bool {
    if labels.is_empty() {
        return false;
    }
    let t = tokens::of(ui);
    let id = ui.make_persistent_id(id_salt);
    let dt = ui.input(|i| i.unstable_dt).clamp(1.0 / 240.0, 0.05);
    let mut changed = false;

    let mut st = ui.data_mut(|d| d.get_temp::<SegmentedState>(id)).unwrap_or_default();
    let gap = 2.0;
    let h = min_h.max(24.0);
    let font = FontId::proportional(type_scale::BODY);
    let sb_font = tokens::font_semibold(type_scale::BODY);
    let gap_total = gap * (labels.len().saturating_sub(1) as f32);

    let widths: Vec<f32> = match layout {
        SegmentedLayout::EqualFill => {
            let total = ui.available_width().max(labels.len() as f32 * 48.0);
            let inner = (total - pad * 2.0 - gap_total).max(24.0);
            vec![inner / labels.len() as f32; labels.len()]
        }
        SegmentedLayout::Intrinsic { min_btn } => labels
            .iter()
            .map(|l| {
                (ui.painter().layout_no_wrap((*l).to_string(), font.clone(), t.ink_primary).size().x + 16.0)
                    .max(min_btn)
            })
            .collect(),
        SegmentedLayout::Proportional { avail_w } => {
            let natural: Vec<f32> = labels
                .iter()
                .map(|l| {
                    (ui.painter().layout_no_wrap((*l).to_string(), sb_font.clone(), t.ink_primary).size().x + 12.0)
                        .max(44.0)
                })
                .collect();
            let inner_avail = (avail_w - pad * 2.0 - gap_total).max(44.0 * labels.len() as f32);
            let nat_sum: f32 = natural.iter().sum();
            if nat_sum < inner_avail {
                let extra = (inner_avail - nat_sum) / labels.len() as f32;
                natural.into_iter().map(|w| w + extra).collect()
            } else {
                let scale = inner_avail / nat_sum.max(1.0);
                natural.into_iter().map(|w| (w * scale).max(44.0)).collect()
            }
        }
    };
    let total_w = widths.iter().sum::<f32>() + pad * 2.0 + gap_total;

    let (bar_rect, _) = ui.allocate_exact_size(Vec2::new(total_w, h + pad * 2.0), Sense::hover());
    paint_well(ui.painter(), bar_rect, outer_r, &t, t.hairline);

    let mut rects = Vec::with_capacity(labels.len());
    let mut x = bar_rect.left() + pad;
    for &bw in &widths {
        rects.push(Rect::from_min_size(Pos2::new(x, bar_rect.top() + pad), Vec2::new(bw, h)));
        x += bw + gap;
    }

    let sel = (*selected).min(labels.len() - 1);
    if let Some(target) = rects.get(sel) {
        let tx = target.left() - bar_rect.left();
        let tw = target.width();
        if !st.init {
            st.x.v = tx;
            st.x.t = tx;
            st.w.v = tw;
            st.w.t = tw;
            st.init = true;
        } else {
            st.x.t = tx;
            st.w.t = tw;
        }
    }
    let moving = st.x.step(dt) | st.w.step(dt);
    if moving {
        ui.ctx().request_repaint();
    }

    let ind = Rect::from_min_size(
        Pos2::new(bar_rect.left() + st.x.v, bar_rect.top() + pad),
        Vec2::new(st.w.v.max(4.0), h),
    );
    paint_machined_surface(
        ui.painter(),
        ind,
        CornerRadius::same(inner_r),
        t.bg_elevated,
        if thumb_accent_edge { t.accent_edge } else { t.hairline },
        false,
        &t,
    );

    for (i, (&lbl, &r)) in labels.iter().zip(&rects).enumerate() {
        let is_en = enabled.and_then(|e| e.get(i).copied()).unwrap_or(true);
        let resp = ui.interact(r, id.with(i), if is_en { Sense::click() } else { Sense::hover() });
        if is_en && resp.clicked() && *selected != i {
            *selected = i;
            changed = true;
        }
        let col = if !is_en {
            t.ink_muted.gamma_multiply(0.62)
        } else if i == sel || resp.hovered() {
            t.ink_primary
        } else {
            t.ink_secondary
        };
        let f = if i == sel && is_en { sb_font.clone() } else { font.clone() };
        ui.painter().text(r.center(), Align2::CENTER_CENTER, lbl, f, col);
    }

    ui.data_mut(|d| d.insert_temp(id, st));
    changed
}

// ------------------------------------------------------------------ disclosure

/// Quiet hairline-separated collapsible disclosure section.
/// Zero nested card boxes; `default_open` seeds the persistent state on first visit.
pub fn disclosure(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    title: &str,
    default_open: bool,
    active_badge: Option<&str>,
    add_body: impl FnOnce(&mut egui::Ui),
) {
    let t = tokens::of(ui);
    let id = ui.make_persistent_id(id_salt);
    let mut open = ui.data_mut(|d| d.get_temp::<bool>(id)).unwrap_or(default_open);

    // Top 1px hairline divider
    let w = ui.available_width().max(120.0);
    let h = tokens::row_height(ui);
    let (sep_rect, _) = ui.allocate_exact_size(Vec2::new(w, 4.0), Sense::hover());
    let sy = sep_rect.center().y.round() + 0.5;
    ui.painter().line_segment(
        [Pos2::new(sep_rect.left(), sy), Pos2::new(sep_rect.right(), sy)],
        Stroke::new(1.0, t.hairline),
    );

    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    if resp.clicked() {
        open = !open;
    }
    if resp.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(radius::CTRL), t.bg_hover);
    }

    let chev = if open { Icon::ChevronDown } else { Icon::ChevronRight };
    let chev_rect = Rect::from_center_size(Pos2::new(rect.left() + 10.0, rect.center().y), Vec2::splat(14.0));
    icons::paint(ui.painter(), chev_rect, chev, if open || resp.hovered() { t.ink_primary } else { t.ink_muted });

    ui.painter().text(
        Pos2::new(rect.left() + 24.0, rect.center().y),
        Align2::LEFT_CENTER,
        title,
        FontId::proportional(type_scale::BODY),
        if open || resp.hovered() { t.ink_primary } else { t.ink_secondary },
    );

    if let Some(badge) = active_badge {
        let mut rx = rect.right() - space::SM;
        if !badge.is_empty() {
            let g = ui.painter().layout_no_wrap(badge.to_string(), FontId::monospace(type_scale::META), t.ink_muted);
            let gw = g.size().x;
            ui.painter().galley(Pos2::new(rx - gw, rect.center().y - g.size().y * 0.5), g, t.ink_muted);
            rx -= gw + 6.0;
        }
        ui.painter().circle_filled(Pos2::new(rx - 3.0, rect.center().y), 3.0, t.accent);
    }

    ui.data_mut(|d| d.insert_temp(id, open));

    if open {
        ui.add_space(space::XS);
        let cr = CornerRadius::same(radius::CARD);
        let inner = egui::Frame::NONE
            .fill(t.bg_well)
            .stroke(Stroke::new(1.0, t.hairline))
            .corner_radius(cr)
            .inner_margin(Margin::same(space::SM as i8))
            .show(ui, |ui| {
                ui.set_min_width((w - space::SM * 2.0).max(80.0));
                add_body(ui);
            });
        let r = inner.response.rect;
        paint_top_edge_line(ui.painter(), r, cr.nw, cr.ne, 1.5, t.well_inset_top);
        paint_bottom_edge_line(ui.painter(), r, cr.sw, cr.se, 1.5, t.well_rim_bottom);
        ui.add_space(space::XS);
    }
}

// ------------------------------------------------------------------ toggle row

/// Full-row accessible switch (`28px` desktop / `44pt` touch).
pub fn toggle_row(ui: &mut egui::Ui, label: &str, on: &mut bool) -> Response {
    let t = tokens::of(ui);
    let touch = tokens::is_touch(ui);
    let h = tokens::row_height(ui);
    let w = ui.available_width().max(120.0);
    let (rect, mut resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    if resp.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(radius::CTRL), t.bg_hover);
    }
    ui.painter().text(
        Pos2::new(rect.left() + space::XS + 2.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(type_scale::BODY),
        if *on || resp.hovered() { t.ink_primary } else { t.ink_secondary },
    );

    let (sw_w, sw_h) = if touch { (40.0, 22.0) } else { (32.0, 18.0) };
    let sw_rect = Rect::from_center_size(
        Pos2::new(rect.right() - sw_w * 0.5 - space::XS, rect.center().y),
        Vec2::new(sw_w, sw_h),
    );
    let sr = CornerRadius::same((sw_h * 0.5) as u8);
    paint_recessed_well(
        ui.painter(),
        sw_rect,
        sr,
        if *on { t.accent_fill_2 } else { t.bg_well },
        if *on { t.accent_edge } else { t.hairline },
        &t,
    );
    let knob_r = sw_h * 0.5 - 2.5;
    let kx = if *on {
        sw_rect.right() - knob_r - 2.5
    } else {
        sw_rect.left() + knob_r + 2.5
    };
    let kc = Pos2::new(kx, sw_rect.center().y);
    ui.painter().circle_filled(kc, knob_r, if *on { t.accent } else { t.ink_muted });
    ui.painter().circle_filled(
        Pos2::new(kc.x, kc.y - knob_r * 0.32),
        (knob_r * 0.42).max(1.2),
        t.shine_top,
    );
    resp
}

// ------------------------------------------------------------------ property row + keyframe diamond

/// Keyframe status for a property row's reserved right-hand diamond column.
#[derive(Clone, Copy, Debug)]
pub struct KeySlot {
    pub on_frame: bool,
    pub has_curve: bool,
}

/// Vector keyframe diamond button (replaces raw Unicode diamonds).
pub fn key_diamond_button(ui: &mut egui::Ui, keyed_on_frame: bool, has_curve: bool) -> Response {
    let t = tokens::of(ui);
    let touch = tokens::is_touch(ui);
    let sz = if touch {
        Vec2::new(space::ROW_TOUCH, space::ROW_TOUCH)
    } else {
        Vec2::new(22.0, space::ROW_DESKTOP)
    };
    let (rect, resp) = ui.allocate_exact_size(sz, Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(radius::CTRL), t.bg_hover);
    }
    let (icon, col) = if keyed_on_frame {
        (Icon::Diamond, t.accent)
    } else if has_curve {
        (Icon::DiamondOutline, t.accent)
    } else if resp.hovered() {
        (Icon::DiamondOutline, t.ink_primary)
    } else {
        (Icon::DiamondOutline, t.ink_muted)
    };
    let ic_rect = Rect::from_center_size(rect.center(), Vec2::splat(13.0));
    icons::paint(ui.painter(), ic_rect, icon, col);
    resp
}

/// Property row with a reserved right-hand keyframe diamond column so keyable and
/// non-keyable rows align to the exact same right edge.
/// Returns `true` if the keyframe diamond was clicked.
pub fn prop_row(
    ui: &mut egui::Ui,
    key_slot: Option<KeySlot>,
    key_tip: &str,
    add_control: impl FnOnce(&mut egui::Ui, f32),
) -> bool {
    let touch = tokens::is_touch(ui);
    let key_w = if touch { space::ROW_TOUCH } else { 22.0 };
    let gap = space::XS;
    let row_h = tokens::row_height(ui);
    let total_w = ui.available_width().max(120.0);
    let ctrl_w = (total_w - key_w - gap).max(80.0);
    let mut key_clicked = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        ui.allocate_ui_with_layout(
            Vec2::new(ctrl_w, row_h),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_width(ctrl_w);
                ui.set_max_width(ctrl_w);
                add_control(ui, ctrl_w);
            },
        );
        if let Some(slot) = key_slot {
            let r = key_diamond_button(ui, slot.on_frame, slot.has_curve);
            let r = if key_tip.is_empty() { r } else { r.on_hover_text(key_tip) };
            key_clicked = r.clicked();
        } else {
            ui.allocate_exact_size(Vec2::new(key_w, row_h), Sense::hover());
        }
    });
    key_clicked
}

// ------------------------------------------------------------------ swatch chip & keycap

/// Quiet neutral chip with a 10px color/material preview dot (replaces candy preset buttons).
pub fn swatch_chip(
    ui: &mut egui::Ui,
    label: &str,
    preview_color: Color32,
    selected: bool,
    width: Option<f32>,
) -> Response {
    let t = tokens::of(ui);
    let h = tokens::row_height(ui);
    let font = FontId::proportional(type_scale::BODY);
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, t.ink_primary);
    let dot_d = 10.0;
    let pad_x = space::SM;
    let gap = 6.0;
    let auto_w = pad_x * 2.0 + dot_d + gap + galley.size().x;
    let w = width.unwrap_or(auto_w).max(52.0);

    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    let cr = CornerRadius::same(radius::CTRL);
    let fill = if selected {
        t.bg_active
    } else if resp.hovered() {
        t.bg_hover
    } else {
        t.bg_elevated
    };
    let border = if selected || resp.hovered() {
        t.accent_edge
    } else {
        t.hairline
    };
    paint_machined_surface(ui.painter(), rect, cr, fill, border, false, &t);

    let dot_center = Pos2::new(rect.left() + pad_x + dot_d * 0.5, rect.center().y);
    let dot_border = Color32::from_rgba_unmultiplied(
        t.ink_primary.r(),
        t.ink_primary.g(),
        t.ink_primary.b(),
        if t.dark { 36 } else { 56 },
    );
    ui.painter().circle_filled(dot_center, dot_d * 0.5, preview_color);
    ui.painter().circle_stroke(dot_center, dot_d * 0.5, Stroke::new(1.0, dot_border));

    let tx = dot_center.x + dot_d * 0.5 + gap;
    let clip = ui.painter().with_clip_rect(Rect::from_min_max(
        Pos2::new(tx, rect.top()),
        Pos2::new(rect.right() - 4.0, rect.bottom()),
    ));
    clip.galley(
        Pos2::new(tx, rect.center().y - galley.size().y * 0.5),
        galley,
        if selected || resp.hovered() { t.ink_primary } else { t.ink_secondary },
    );
    resp
}

// ------------------------------------------------------------------ Wave 2 shell primitives

/// Single-hairline opaque panel capsule frame for floating mobile clusters and decks,
/// with grounded soft shadow. Prefer [`show_capsule`] when you also want machined specular top shine.
pub fn capsule_frame(t: &Tokens, corner_r: u8, margin: Margin) -> egui::Frame {
    egui::Frame::NONE
        .fill(t.bg_panel)
        .stroke(Stroke::new(1.0, t.hairline))
        .corner_radius(CornerRadius::same(corner_r))
        .shadow(float_shadow(t))
        .inner_margin(margin)
}

/// Show a floating machined capsule (`bg_panel` + grounded shadow + curved 1px top specular shine
/// + subtle bottom chamfer + crisp hairline border).
pub fn show_capsule<R>(
    ui: &mut egui::Ui,
    t: &Tokens,
    corner_r: u8,
    margin: Margin,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<R> {
    let ir = capsule_frame(t, corner_r, margin).show(ui, add_contents);
    let r = ir.response.rect;
    paint_top_edge_line(ui.painter(), r, corner_r, corner_r, 1.5, t.shine_top);
    paint_bottom_edge_line(ui.painter(), r, corner_r, corner_r, 1.5, t.chamfer_bottom);
    ir
}

/// Paint a quiet 1px hairline vertical divider with 8px horizontal rhythm.
pub fn hairline_vsep(ui: &mut egui::Ui, height: f32) {
    let t = tokens::of(ui);
    let h = height.max(12.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(space::SM, h), Sense::hover());
    let x = rect.center().x.round() + 0.5;
    ui.painter().line_segment(
        [Pos2::new(x, rect.top() + 3.0), Pos2::new(x, rect.bottom() - 3.0)],
        Stroke::new(1.0, t.hairline),
    );
}

/// Borderless ghost desktop tool-rail button: transparent when inactive, subtle
/// `bg_hover` on hover, and `bg_active` + `accent` icon + 2px left lavender bar when active.
pub fn tool_rail_button(ui: &mut egui::Ui, icon: Icon, active: bool, min_size: Vec2) -> Response {
    let t = tokens::of(ui);
    let enabled = ui.is_enabled();
    let (rect, resp) = ui.allocate_exact_size(min_size, Sense::click());
    let hovered = enabled && resp.hovered();
    let cr = CornerRadius::same(radius::CTRL);

    if active && enabled {
        paint_machined_surface(ui.painter(), rect, cr, t.bg_active, t.hairline, false, &t);
        let bar = Rect::from_min_max(
            Pos2::new(rect.left() + 1.0, rect.top() + 7.0),
            Pos2::new(rect.left() + 3.0, rect.bottom() - 7.0),
        );
        ui.painter().rect_filled(bar, CornerRadius::same(1), t.accent);
    } else if hovered {
        ui.painter().rect_filled(rect, cr, t.bg_hover);
    }

    let ic_col = if !enabled {
        t.ink_muted.gamma_multiply(0.62)
    } else if active {
        t.accent
    } else if hovered {
        t.ink_primary
    } else {
        t.ink_secondary
    };
    let ic_rect = Rect::from_center_size(rect.center(), Vec2::splat(16.0));
    icons::paint(ui.painter(), ic_rect, icon, ic_col);
    resp
}

/// Subtle 1px hairline-bordered toggle pill (`bg_elevated` when inactive so toggles like
/// `Locked` never read like stray floating text; `bg_active` + `accent_edge` when active).
pub fn pill_toggle_button(
    ui: &mut egui::Ui,
    icon: Option<Icon>,
    label: &str,
    active: bool,
    min_size: Vec2,
) -> Response {
    let t = tokens::of(ui);
    let has_text = !label.is_empty();
    let pad_x = if has_text { space::SM } else { 0.0 };
    let icon_w = if icon.is_some() { 15.0 } else { 0.0 };
    let gap = if icon.is_some() && has_text { 6.0 } else { 0.0 };
    let font = FontId::proportional(type_scale::BODY);
    let galley = if has_text {
        Some(ui.painter().layout_no_wrap(label.to_string(), font, t.ink_primary))
    } else {
        None
    };
    let text_w = galley.as_ref().map_or(0.0, |g| g.size().x);
    let w = (pad_x * 2.0 + icon_w + gap + text_w).max(min_size.x);
    let h = min_size.y.max(space::ROW_DESKTOP);

    let enabled = ui.is_enabled();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    let hovered = enabled && resp.hovered();
    let cr = CornerRadius::same(radius::CTRL);

    let fill = if active && enabled {
        t.bg_active
    } else if hovered {
        t.bg_hover
    } else {
        t.bg_elevated
    };
    let border = if (active && enabled) || hovered || resp.has_focus() {
        t.accent_edge
    } else {
        t.hairline
    };
    paint_machined_surface(ui.painter(), rect, cr, fill, border, false, &t);

    let fg = if !enabled {
        t.ink_muted.gamma_multiply(0.62)
    } else if active || hovered {
        t.ink_primary
    } else {
        t.ink_secondary
    };
    let content_w = icon_w + gap + text_w;
    let mut x = rect.center().x - content_w * 0.5;
    if let Some(ic) = icon {
        let ic_rect = Rect::from_center_size(Pos2::new(x + icon_w * 0.5, rect.center().y), Vec2::splat(15.0));
        let ic_col = if active && enabled { t.accent } else { fg };
        icons::paint(ui.painter(), ic_rect, ic, ic_col);
        x += icon_w + gap;
    }
    if let Some(g) = galley {
        ui.painter().galley(Pos2::new(x, rect.center().y - g.size().y * 0.5), g, fg);
    }
    resp
}

/// Recessed single-line text well (`28px` desktop / `32px` touch) with vertically centered
/// text so touch `interact_size.y = 44pt` never stretches `TextEdit` into an oversized box.
pub fn well_text_edit(
    ui: &mut egui::Ui,
    id: egui::Id,
    text: &mut String,
    hint: &str,
    width: f32,
) -> Response {
    let t = tokens::of(ui);
    let touch = tokens::is_touch(ui);
    let slot_h = if touch { space::ROW_TOUCH } else { space::ROW_DESKTOP };
    let well_h = if touch { 32.0 } else { space::ROW_DESKTOP };
    let w = width.max(60.0);

    let (slot_rect, _) = ui.allocate_exact_size(Vec2::new(w, slot_h), Sense::hover());
    let well_rect = Rect::from_center_size(slot_rect.center(), Vec2::new(w, well_h));
    let focused = ui.memory(|m| m.has_focus(id));
    let border = if focused { t.accent } else { t.hairline };
    paint_well(ui.painter(), well_rect, radius::CTRL, &t, border);

    let edit_h = 18.0;
    let edit_rect = Rect::from_center_size(
        well_rect.center(),
        Vec2::new((well_rect.width() - 14.0).max(24.0), edit_h),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(edit_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    child.spacing_mut().interact_size.y = edit_h;
    let mut te = egui::TextEdit::singleline(text)
        .id(id)
        .font(FontId::proportional(type_scale::BODY))
        .desired_width(edit_rect.width())
        .frame(egui::Frame::NONE);
    if !hint.is_empty() {
        te = te.hint_text(hint);
    }
    child.add(te)
}

/// Quiet icon + label + trailing chevron trigger button (for `[Mode v]`, `[Shading v]`, `[More v]`).
pub fn dropdown_button(
    ui: &mut egui::Ui,
    icon: Option<Icon>,
    label: &str,
    active: bool,
    bordered: bool,
    min_size: Vec2,
) -> Response {
    dropdown_button_r(ui, icon, label, active, bordered, min_size, radius::CTRL)
}

/// Same as [`dropdown_button`] with an explicit corner radius (for concentric mobile capsules).
pub fn dropdown_button_r(
    ui: &mut egui::Ui,
    icon: Option<Icon>,
    label: &str,
    active: bool,
    bordered: bool,
    min_size: Vec2,
    corner_r: u8,
) -> Response {
    let t = tokens::of(ui);
    let has_text = !label.is_empty();
    let pad_x = space::SM;
    let icon_w = if icon.is_some() { 15.0 } else { 0.0 };
    let gap_l = if icon.is_some() && has_text { 6.0 } else { 0.0 };
    let chev_w = 12.0;
    let gap_r = if has_text || icon.is_some() { 4.0 } else { 0.0 };
    let font = if active {
        tokens::font_semibold(type_scale::BODY)
    } else {
        FontId::proportional(type_scale::BODY)
    };
    let galley = if has_text {
        Some(ui.painter().layout_no_wrap(label.to_string(), font, t.ink_primary))
    } else {
        None
    };
    let text_w = galley.as_ref().map_or(0.0, |g| g.size().x);
    let w = (pad_x * 2.0 + icon_w + gap_l + text_w + gap_r + chev_w).max(min_size.x);
    let h = min_size.y.max(space::ROW_DESKTOP);

    let enabled = ui.is_enabled();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    let hovered = enabled && resp.hovered();
    let cr = CornerRadius::same(corner_r);

    if active && enabled {
        let edge = if bordered { t.accent_edge } else { t.hairline };
        paint_machined_surface(ui.painter(), rect, cr, t.bg_active, edge, false, &t);
    } else if hovered {
        if bordered {
            paint_machined_surface(ui.painter(), rect, cr, t.bg_hover, t.accent_edge, false, &t);
        } else {
            ui.painter().rect_filled(rect, cr, t.bg_hover);
        }
    } else if bordered {
        paint_machined_surface(ui.painter(), rect, cr, t.bg_elevated, t.hairline, false, &t);
    }

    let fg = if !enabled {
        t.ink_muted.gamma_multiply(0.62)
    } else if active || hovered {
        t.ink_primary
    } else {
        t.ink_secondary
    };
    let content_w = icon_w + gap_l + text_w + gap_r + chev_w;
    let mut x = rect.center().x - content_w * 0.5;
    if let Some(ic) = icon {
        let ic_rect = Rect::from_center_size(Pos2::new(x + icon_w * 0.5, rect.center().y), Vec2::splat(15.0));
        icons::paint(ui.painter(), ic_rect, ic, if active && enabled { t.accent } else { fg });
        x += icon_w + gap_l;
    }
    if let Some(g) = galley {
        ui.painter().galley(Pos2::new(x, rect.center().y - g.size().y * 0.5), g, fg);
        x += text_w + gap_r;
    } else if icon.is_some() {
        x += gap_r;
    }
    let chev_rect = Rect::from_center_size(Pos2::new(x + chev_w * 0.5, rect.center().y), Vec2::splat(12.0));
    icons::paint(ui.painter(), chev_rect, Icon::ChevronDown, t.ink_muted);
    resp
}

/// Same as [`dropdown_button_r`] with an explicit maximum width so long
/// translated labels (e.g. Spanish mode names) truncate cleanly on narrow phones.
#[allow(clippy::too_many_arguments)]
pub fn dropdown_button_clamped(
    ui: &mut egui::Ui,
    icon: Option<Icon>,
    label: &str,
    active: bool,
    bordered: bool,
    min_size: Vec2,
    max_width: f32,
    corner_r: u8,
) -> Response {
    let t = tokens::of(ui);
    let has_text = !label.is_empty();
    let pad_x = space::SM;
    let icon_w = if icon.is_some() { 15.0 } else { 0.0 };
    let gap_l = if icon.is_some() && has_text { 6.0 } else { 0.0 };
    let chev_w = 12.0;
    let gap_r = if has_text || icon.is_some() { 4.0 } else { 0.0 };
    let font = if active {
        tokens::font_semibold(type_scale::BODY)
    } else {
        FontId::proportional(type_scale::BODY)
    };
    let galley = if has_text {
        Some(ui.painter().layout_no_wrap(label.to_string(), font, t.ink_primary))
    } else {
        None
    };
    let text_w = galley.as_ref().map_or(0.0, |g| g.size().x);
    let natural_w = (pad_x * 2.0 + icon_w + gap_l + text_w + gap_r + chev_w).max(min_size.x);
    let w = natural_w.min(max_width.max(min_size.x.min(max_width)));
    let h = min_size.y.max(space::ROW_DESKTOP);

    let enabled = ui.is_enabled();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    let hovered = enabled && resp.hovered();
    let cr = CornerRadius::same(corner_r);

    if active && enabled {
        let edge = if bordered { t.accent_edge } else { t.hairline };
        paint_machined_surface(ui.painter(), rect, cr, t.bg_active, edge, false, &t);
    } else if hovered {
        if bordered {
            paint_machined_surface(ui.painter(), rect, cr, t.bg_hover, t.accent_edge, false, &t);
        } else {
            ui.painter().rect_filled(rect, cr, t.bg_hover);
        }
    } else if bordered {
        paint_machined_surface(ui.painter(), rect, cr, t.bg_elevated, t.hairline, false, &t);
    }

    let fg = if !enabled {
        t.ink_muted.gamma_multiply(0.62)
    } else if active || hovered {
        t.ink_primary
    } else {
        t.ink_secondary
    };
    let chev_x = rect.right() - pad_x - chev_w * 0.5;
    let max_text_right = (chev_x - chev_w * 0.5 - gap_r).max(rect.left() + pad_x);
    let mut x = rect.left() + pad_x;
    if natural_w <= w {
        let content_w = icon_w + gap_l + text_w + gap_r + chev_w;
        x = rect.center().x - content_w * 0.5;
    }
    if let Some(ic) = icon {
        let ic_rect = Rect::from_center_size(Pos2::new(x + icon_w * 0.5, rect.center().y), Vec2::splat(15.0));
        icons::paint(ui.painter(), ic_rect, ic, if active && enabled { t.accent } else { fg });
        x += icon_w + gap_l;
    }
    if let Some(g) = galley {
        let clip = ui.painter().with_clip_rect(Rect::from_min_max(
            Pos2::new(x, rect.top()),
            Pos2::new(max_text_right.max(x), rect.bottom()),
        ));
        clip.galley(Pos2::new(x, rect.center().y - g.size().y * 0.5), g, fg);
    }
    let chev_pos_x = if natural_w <= w {
        x + text_w + gap_r + chev_w * 0.5
    } else {
        chev_x
    };
    let chev_rect = Rect::from_center_size(Pos2::new(chev_pos_x, rect.center().y), Vec2::splat(12.0));
    icons::paint(ui.painter(), chev_rect, Icon::ChevronDown, t.ink_muted);
    resp
}

/// Uniform quiet menu row (`28px` desktop / `44pt` touch): 16px vector icon column +
/// 8px gap + translated label + optional right-aligned monospace shortcut keycap.
pub fn menu_row(
    ui: &mut egui::Ui,
    icon: Option<Icon>,
    label: &str,
    shortcut: &str,
    active: bool,
    enabled: bool,
) -> Response {
    let t = tokens::of(ui);
    let h = tokens::row_height(ui);
    let font = FontId::proportional(type_scale::BODY);
    let sc_font = FontId::monospace(type_scale::META);
    let lbl_g = ui.painter().layout_no_wrap(label.to_string(), font, t.ink_primary);
    let shortcut = if crate::ui::shell::is_touch_ui(ui.ctx()) {
        ""
    } else {
        shortcut
    };
    let sc_g = if shortcut.is_empty() {
        None
    } else {
        Some(ui.painter().layout_no_wrap(shortcut.to_string(), sc_font, t.ink_muted))
    };
    let sc_w = sc_g.as_ref().map_or(0.0, |g| g.size().x + 14.0);
    let min_w = space::SM + 16.0 + space::SM + lbl_g.size().x + space::MD + sc_w + space::SM;
    let w = ui.available_width().max(min_w);

    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), sense);
    let hovered = enabled && resp.hovered();
    let cr = CornerRadius::same(radius::CTRL);

    if active && enabled {
        ui.painter().rect_filled(rect, cr, t.bg_active);
    } else if hovered {
        ui.painter().rect_filled(rect, cr, t.bg_hover);
    }

    let fg = if !enabled {
        t.ink_muted.gamma_multiply(0.62)
    } else if active || hovered {
        t.ink_primary
    } else {
        t.ink_secondary
    };
    let ic_col = if !enabled {
        t.ink_muted.gamma_multiply(0.62)
    } else if active {
        t.accent
    } else if hovered {
        t.ink_primary
    } else {
        t.ink_muted
    };

    let ic_rect = Rect::from_center_size(Pos2::new(rect.left() + space::SM + 8.0, rect.center().y), Vec2::splat(15.0));
    if let Some(ic) = icon {
        icons::paint(ui.painter(), ic_rect, ic, ic_col);
    } else if active && enabled {
        icons::paint(ui.painter(), ic_rect, Icon::Check, t.accent);
    }

    let text_x = rect.left() + space::SM + 16.0 + space::SM;
    let text_max_x = (rect.right() - space::SM - sc_w).max(text_x + 16.0);
    let clip = ui.painter().with_clip_rect(Rect::from_min_max(
        Pos2::new(text_x, rect.top()),
        Pos2::new(text_max_x, rect.bottom()),
    ));
    clip.galley(Pos2::new(text_x, rect.center().y - lbl_g.size().y * 0.5), lbl_g, fg);

    if let Some(sg) = sc_g {
        let kw = sg.size().x + 8.0;
        let kr = Rect::from_center_size(
            Pos2::new(rect.right() - space::SM - kw * 0.5, rect.center().y),
            Vec2::new(kw, 18.0),
        );
        ui.painter().rect_filled(kr, CornerRadius::same(radius::KEYCAP), t.bg_deep);
        ui.painter().rect_stroke(kr, CornerRadius::same(radius::KEYCAP), Stroke::new(1.0, t.hairline), StrokeKind::Inside);
        ui.painter().galley(
            Pos2::new(kr.center().x - sg.size().x * 0.5, kr.center().y - sg.size().y * 0.5),
            sg,
            t.ink_muted,
        );
    }
    resp
}

/// Analytical-spring segmented bar with per-segment enablement flags (for contextual mode switchers).
pub fn segmented_bar_enabled(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    labels: &[&str],
    enabled: &[bool],
    selected: &mut usize,
    min_h: f32,
) -> bool {
    segmented_bar_core(
        ui,
        id_salt,
        labels,
        Some(enabled),
        selected,
        min_h,
        SegmentedLayout::Intrinsic { min_btn: 46.0 },
        radius::CARD,
        radius::CTRL,
        2.0,
        true,
    )
}

/// Proportional-width touch-friendly tab strip stretched across `avail_w` so every tab
/// stays `>= 44pt` tall and allocates wider slots to longer labels without truncation.
pub fn proportional_segmented_bar(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    labels: &[&str],
    selected: &mut usize,
    avail_w: f32,
    min_h: f32,
) -> bool {
    proportional_segmented_bar_r(
        ui,
        id_salt,
        labels,
        selected,
        avail_w,
        min_h,
        radius::CARD,
        radius::CTRL,
        2.0,
    )
}

/// Concentric-radius variant of [`proportional_segmented_bar`] (e.g. `12pt` outer / `9pt` inner
/// with `3pt` padding for the Mobile Portrait Deep Sheet tab bar).
#[allow(clippy::too_many_arguments)]
pub fn proportional_segmented_bar_r(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    labels: &[&str],
    selected: &mut usize,
    avail_w: f32,
    min_h: f32,
    outer_r: u8,
    inner_r: u8,
    pad: f32,
) -> bool {
    segmented_bar_core(
        ui,
        id_salt,
        labels,
        None,
        selected,
        min_h,
        SegmentedLayout::Proportional { avail_w },
        outer_r,
        inner_r,
        pad,
        false,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::scrub::{
        elastic_scrub, elastic_scrub_u32, elastic_scrub_usize, elastic_scrub_w,
        elastic_touch_rail_with_icon, elastic_vec3,
    };
    use atlas_core::glam::Vec3;

    #[test]
    fn chrome_widgets_render_in_dark_and_light_without_panic() {
        let ctx = egui::Context::default();
        for dark in [true, false] {
            let prefs = crate::app::Prefs { dark, ..Default::default() };
            crate::theme::apply(&ctx, &prefs);
            let mut val = 0.16_f32;
            let mut iv = 2_u32;
            let mut uv = 4_usize;
            let mut v3 = Vec3::new(1.0, 2.0, 3.0);
            let mut on = true;
            let mut tab = 0usize;
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    elastic_scrub(ui, "s1", "Width", &mut val, 0.02, 0.40, 0.01, " m", true);
                    elastic_scrub_u32(ui, "u1", "Levels", &mut iv, 0, 5, "");
                    elastic_scrub_usize(ui, "us1", "Count", &mut uv, 1, 50, "");
                    elastic_vec3(ui, "v1", &mut v3, 0.05, " m", None);
                    prop_row(ui, Some(KeySlot { on_frame: true, has_curve: true }), "Key", |ui, w| {
                        elastic_scrub_w(ui, "p1", "Opacity", &mut val, 0.0, 1.0, 0.01, "", false, Some(w));
                    });
                    disclosure(ui, "d1", "Physics", true, Some("Active"), |ui| {
                        toggle_row(ui, "UV Checker", &mut on);
                    });
                    swatch_chip(ui, "Gold", egui::Color32::GOLD, true, None);
                    let _ = elastic_touch_rail_with_icon(
                        ui,
                        "r1",
                        Icon::Sliders,
                        "Width",
                        &mut val,
                        0.02,
                        0.40,
                        0.01,
                        0.16,
                        false,
                        " m",
                        false,
                        0.0,
                        false,
                    );
                    segmented_bar(ui, "g1", &["Model", "Sculpt", "Look", "Animate"], &mut tab, 28.0);
                    primary_cta(ui, Some(Icon::Render), "Render", Vec2::new(72.0, 30.0));
                });
            });
            out.textures_delta.clear();
        }
    }
}

/// Keep the keyboard on a text field that is open for typing (rename,
/// typed values). Asking for focus every frame made egui interrupt the
/// input method each frame, which on Android hides and shows the on-screen
/// keyboard again and again; ask only when the field does not have it
/// (and not on the frame it was given up, so a tap elsewhere still ends it).
pub fn keep_focus(r: &egui::Response) {
    if !r.has_focus() && !r.lost_focus() {
        r.request_focus();
    }
}
