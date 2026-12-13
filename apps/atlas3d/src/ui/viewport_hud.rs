//! Contrast-safe Viewport HUD, themed Light markers, and 4 native vector Nav Gizmo
//! buttons (Zoom, Pan, Ortho/Persp, Frame All - deleting the duplicate Camera circle).

use crate::app::{App, Mode};
use crate::tr;
use crate::ui::icons::{self, Icon};
use crate::ui::primitives::{float_shadow, paint_machined_surface};
use crate::ui::tokens::{self, radius, space, type_scale};
use crate::viewport::leave_camera_view;
use eframe::egui::{self, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, Vec2};

/// Draw the single contrast-safe top-left Viewport HUD pill on Desktop.
/// Hidden on Mobile (`MobilePortrait` / `MobileLandscape`) for a clean, unobstructed SaaS canvas.
pub fn draw_top_left_hud(
    app: &App,
    ctx: &egui::Context,
    painter: &egui::Painter,
    rect: Rect,
) {
    let is_mobile = ctx
        .data(|d| d.get_temp::<bool>(egui::Id::unique("atlas_is_mobile")))
        .unwrap_or(false);
    if is_mobile {
        return;
    }

    let t = tokens::ctx(ctx);
    let view_name = if app.camera_view {
        tr("Camera")
    } else if app.view.ortho {
        tr("Orthographic")
    } else {
        tr("Perspective")
    };
    let obj_name = app
        .active_object()
        .map(|o| o.name.as_str())
        .unwrap_or("");
    let mode_suffix = match app.mode {
        Mode::Object => "",
        Mode::Edit => tr("Edit"),
        Mode::Pose => tr("Pose"),
        Mode::Sculpt => tr("Sculpt"),
        Mode::Paint => tr("Paint"),
        Mode::Draw => tr("Draw"),
    };
    let frame = app.frame as i32;

    let mut text = view_name.to_string();
    if !mode_suffix.is_empty() {
        text.push_str("  |  ");
        text.push_str(mode_suffix);
    }
    text.push_str(&format!("  |  f{frame}"));
    if !obj_name.is_empty() {
        text.push_str("  |  ");
        text.push_str(obj_name);
    }

    let font = FontId::proportional(type_scale::META);
    let galley = painter.layout_no_wrap(text, font, t.ink_primary);
    let pad = Vec2::new(space::SM + 2.0, 5.0);
    let pos = Pos2::new(rect.min.x + 10.0, rect.min.y + space::SM);
    let pill = Rect::from_min_size(pos, galley.size() + pad * 2.0);
    let cr = CornerRadius::same(radius::CARD);

    paint_machined_surface(
        painter,
        pill,
        cr,
        t.bg_panel.gamma_multiply(0.95),
        t.hairline,
        true,
        &t,
    );
    painter.galley(pill.min + pad, galley, t.ink_primary);
}

/// Clickable quiet `Isolated | Exit` pill shown on both Desktop and Mobile whenever
/// selection isolation is active so users never wonder where hidden objects went.
pub fn draw_isolated_pill(app: &mut App, ui: &mut egui::Ui, rect: Rect) {
    if app.scene.isolated_hidden.is_empty() {
        return;
    }
    let ctx = ui.ctx();
    let t = tokens::ctx(ctx);
    let mobile_top = ctx
        .data(|d| d.get_temp::<f32>(egui::Id::unique("mobile_top_inset")))
        .unwrap_or(0.0);
    let label = format!("{}  |  {}", tr("Isolated"), tr("Exit"));
    let font = tokens::font_semibold(type_scale::META);
    let painter = ui.painter_at(rect);
    let galley = painter.layout_no_wrap(label, font, t.ink_primary);
    let icon_w = 14.0;
    let pad = Vec2::new(space::SM + 2.0, 5.0);
    let size = Vec2::new(galley.size().x + icon_w + space::XS + pad.x * 2.0, (galley.size().y + pad.y * 2.0).max(26.0));
    let pos = Pos2::new(
        rect.center().x - size.x * 0.5,
        rect.min.y + space::SM + mobile_top,
    );
    let pill = Rect::from_min_size(pos, size);
    let resp = ui.interact(pill, ui.make_persistent_id("atlas_isolated_exit_pill"), Sense::click());
    let fill = if resp.hovered() { t.bg_hover } else { t.bg_elevated.gamma_multiply(0.96) };
    let border = if resp.hovered() { t.accent } else { t.warn };
    paint_machined_surface(
        &painter,
        pill,
        CornerRadius::same(radius::CARD),
        fill,
        border,
        true,
        &t,
    );
    let ic_rect = Rect::from_center_size(
        Pos2::new(pill.min.x + pad.x + icon_w * 0.5, pill.center().y),
        Vec2::splat(icon_w),
    );
    icons::paint(&painter, ic_rect, Icon::Eye, t.warn);
    let text_pos = Pos2::new(
        ic_rect.max.x + space::XS,
        pill.center().y - galley.size().y * 0.5,
    );
    painter.galley(text_pos, galley, t.ink_primary);
    let tip = if crate::ui::shell::is_touch_ui(ctx) {
        tr("Exit isolated view and show all objects").to_string()
    } else {
        format!("{} (/)", tr("Exit isolated view and show all objects"))
    };
    if resp.on_hover_text(tip).clicked() {
        app.toggle_isolate();
    }
}

/// Paint a crisp themed vector Light marker in the 3D viewport (replaces raw lightbulb emoji).
pub fn draw_light_marker(painter: &egui::Painter, center: Pos2, selected: bool, dark: bool) {
    let t = tokens::tokens(dark);
    let bg = if selected { t.bg_active } else { t.bg_elevated };
    let border = if selected { t.accent } else { t.hairline };
    let ic_col = if selected { t.accent } else { t.warn };
    painter.circle_filled(center, 10.0, bg);
    painter.circle_stroke(center, 10.0, Stroke::new(1.25, border));
    icons::paint(
        painter,
        Rect::from_center_size(center, Vec2::splat(13.0)),
        Icon::Light,
        ic_col,
    );
}

/// Paint the 4 themed native vector Nav Gizmo buttons under the 3D axis ball
/// (`Zoom`, `Pan`, `Ortho/Persp`, `Frame All` - duplicate `Camera` removed).
/// Returns the union bounding `Rect` of the painted buttons so sculpt input can exclude only the real gizmo.
#[allow(clippy::too_many_arguments)]
pub fn draw_nav_buttons(
    app: &mut App,
    ui: &mut egui::Ui,
    rect: Rect,
    center: Pos2,
    ball_radius: f32,
    edge: f32,
    scale: f32,
    interactive: bool,
) -> Rect {
    let t = tokens::of(ui);
    let bottom_inset = ui
        .ctx()
        .data(|d| d.get_temp::<f32>(egui::Id::unique("mobile_bottom_inset")))
        .unwrap_or(0.0);
    let bs = if app.prefs.touch {
        space::ROW_TOUCH
    } else {
        (28.0 * scale).clamp(28.0, 30.0)
    };
    let short_touch = app.prefs.touch && rect.height() < 500.0;
    let gap = if short_touch { 4.0 } else { 6.0 };
    let count = 4.0;
    let mut y = center.y + ball_radius + if short_touch { 6.0 } else { 10.0 };
    let safe_bottom = rect.max.y - bottom_inset - 8.0;
    let stack_h = count * bs + (count - 1.0) * gap;
    let horizontal = y + stack_h > safe_bottom;
    let mut x = if horizontal {
        (rect.max.x - count * (bs + gap) + gap - edge).max(rect.min.x + 8.0)
    } else {
        center.x - bs * 0.5
    };
    if horizontal {
        y = y.min((safe_bottom - bs).max(rect.min.y + 8.0));
    }

    let mut bounds = Rect::NOTHING;
    let mut nav_btn =
        |ui: &mut egui::Ui, icon: Icon, tip: &str, sense: Sense, active: bool| -> egui::Response {
            let br = Rect::from_min_size(Pos2::new(x, y), Vec2::splat(bs));
            bounds = bounds.union(br);
            if horizontal {
                x += bs + gap;
            } else {
                y += bs + gap;
            }
            let resp = ui.interact(br, ui.scope_id().with(tip), sense);
            let hovered = resp.hovered() || resp.dragged();
            let fill = if active {
                t.bg_active
            } else if hovered {
                t.bg_hover
            } else {
                t.bg_elevated
            };
            let border = if active {
                t.accent
            } else if hovered {
                t.accent_edge
            } else {
                t.hairline
            };
            let ic_col = if active {
                t.accent
            } else if hovered {
                t.ink_primary
            } else {
                t.ink_secondary
            };
            let p = ui.painter_at(rect);
            let cr_circle = CornerRadius::same((bs * 0.5).round() as u8);
            p.add(float_shadow(&t).as_shape(br, cr_circle));
            p.circle_filled(br.center(), bs * 0.5, fill);
            // Subtle machined top specular arc inside the circular button
            let r_in = bs * 0.5 - 1.5;
            let arc: Vec<Pos2> = [-128.0_f32, -108.0, -90.0, -72.0, -52.0]
                .into_iter()
                .map(|deg| {
                    let a = deg.to_radians();
                    Pos2::new(br.center().x + r_in * a.cos(), br.center().y + r_in * a.sin())
                })
                .collect();
            p.add(egui::Shape::line(arc, Stroke::new(1.0, t.shine_top)));
            p.circle_stroke(br.center(), bs * 0.5, Stroke::new(1.0, border));
            icons::paint(
                &p,
                Rect::from_center_size(br.center(), Vec2::splat(bs * 0.52)),
                icon,
                ic_col,
            );
            resp.on_hover_text(tr(tip))
        };

    let z = nav_btn(ui, Icon::Zoom, "Drag up/down to zoom", Sense::drag(), false);
    if interactive && z.dragged() {
        leave_camera_view(app);
        app.view.zoom(1.0 + z.drag_delta().y * 0.01);
    }

    let p = nav_btn(ui, Icon::Pan, "Drag to pan the view", Sense::drag(), false);
    if interactive && p.dragged() {
        leave_camera_view(app);
        let d = p.drag_delta();
        app.view.pan(atlas_core::glam::Vec2::new(d.x, d.y), rect.height());
    }

    let ortho = app.view.ortho;
    if nav_btn(
        ui,
        Icon::Ortho,
        "Perspective / Orthographic (5)",
        Sense::click(),
        ortho,
    )
    .clicked()
        && interactive
    {
        app.view.ortho = !app.view.ortho;
    }

    if nav_btn(
        ui,
        Icon::FrameAll,
        "Frame all objects (Home)",
        Sense::click(),
        false,
    )
    .clicked()
        && interactive
    {
        app.frame_all();
    }
    bounds
}

/// Contrast-safe modal banner (Transform / Knife) anchored neatly below top inset.
pub fn draw_modal_banner(
    ctx: &egui::Context,
    painter: &egui::Painter,
    rect: Rect,
    text: &str,
    danger: bool,
) {
    let t = tokens::ctx(ctx);
    let mobile_top = ctx
        .data(|d| d.get_temp::<f32>(egui::Id::unique("mobile_top_inset")))
        .unwrap_or(0.0);
    let galley = painter.layout_no_wrap(
        text.to_string(),
        FontId::proportional(type_scale::BODY),
        t.ink_primary,
    );
    let pad = Vec2::new(10.0, 5.0);
    let pos = Pos2::new(
        rect.center().x - galley.size().x * 0.5,
        rect.min.y + space::SM + mobile_top,
    );
    let pill = Rect::from_min_size(pos - pad, galley.size() + pad * 2.0);
    let cr = CornerRadius::same(radius::CARD);
    let border = if danger { t.danger } else { t.accent };
    paint_machined_surface(painter, pill, cr, t.bg_elevated, border, true, &t);
    painter.galley(pos, galley, t.ink_primary);
}
