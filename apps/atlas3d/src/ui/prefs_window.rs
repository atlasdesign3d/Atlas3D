//! Preferences window laid out like ATLAS 2.3 (Godot): a centred dialog with
//! a title and ✕, the tabs Interface / Viewport / Performance / Saving (plus
//! Favorites and, on desktop, Keyboard shortcuts), "label | field" rows with
//! grey help text under them, and a Close button that never scrolls away.

use crate::app::App;
use crate::tr;
use atlas_core::i18n::Lang;
use atlas_core::perf::Profile;
use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, RichText, Sense, Stroke, Vec2};

const DIALOG_BG: Color32 = Color32::from_rgb(0x18, 0x19, 0x1E);
const FIELD_BG: Color32 = Color32::from_rgb(0x0E, 0x0F, 0x12);
const COMBO_BG: Color32 = Color32::from_rgb(0x24, 0x27, 0x2E);
const EDGE: Color32 = Color32::from_rgb(0x34, 0x37, 0x40);
const TAB_LINE: Color32 = Color32::from_rgb(0x9B, 0x5C, 0xF6);
const HELP: Color32 = Color32::from_rgb(0x9A, 0x9D, 0xA6);
const FIELD_H: f32 = 40.0;

/// Tabs in order; the last one only exists on desktop.
const TABS: [&str; 6] = ["Interface", "Viewport", "Performance", "Saving", "Favorites", "Keyboard shortcuts"];

pub fn show(app: &mut App, ctx: &egui::Context) {
    if !app.ui_state.prefs_open {
        return;
    }
    let touch = crate::ui::shell::is_touch_ui(ctx);
    let tabs = if touch { 5 } else { 6 };
    if app.ui_state.ux.prefs_tab as usize >= tabs {
        app.ui_state.ux.prefs_tab = 0;
    }
    let dark = crate::ui::tokens::ctx(ctx).dark;
    let free = crate::ui::shell::editor_free_rect(ctx);
    let w = (free.width() - 16.0).clamp(260.0, 700.0);
    let h = (free.height() - 4.0).clamp(220.0, 640.0);
    let rect = Rect::from_center_size(Pos2::new(free.center().x, free.top() + 2.0 + h * 0.5), Vec2::new(w, h));
    let mut close = false;
    egui::Area::new(egui::Id::unique("prefs_window"))
        .fixed_pos(rect.min)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            let bg = if dark { DIALOG_BG } else { ui.visuals().window_fill };
            ui.painter().rect(rect, CornerRadius::same(14), bg, Stroke::new(1.0, if dark { EDGE } else { ui.visuals().window_stroke.color }), egui::StrokeKind::Inside);
            // Swallow taps on the dialog so they don't reach the scene behind it.
            ui.interact(rect, egui::Id::unique("prefs_bg"), Sense::click());
            let ink = ui.visuals().strong_text_color();
            // Header: centred title and ✕.
            let head = Rect::from_min_size(rect.min, Vec2::new(w, 50.0));
            ui.painter().text(head.center(), Align2::CENTER_CENTER, tr("Preferences"), FontId::proportional(17.0), ink);
            let x_rect = Rect::from_center_size(Pos2::new(head.right() - 24.0, head.center().y + 4.0), Vec2::splat(36.0));
            let x = ui.interact(x_rect, egui::Id::unique("prefs_x"), Sense::click());
            let c = x_rect.center();
            let s = 8.0;
            let st = Stroke::new(3.0, ink);
            ui.painter().line_segment([c + Vec2::new(-s, -s), c + Vec2::new(s, s)], st);
            ui.painter().line_segment([c + Vec2::new(-s, s), c + Vec2::new(s, -s)], st);
            close |= x.clicked();

            // Tabs with a purple underline.
            let tab_y = head.bottom() + 4.0;
            let mut tx = rect.left() + 26.0;
            for (i, name) in TABS.iter().take(tabs).enumerate() {
                let on = app.ui_state.ux.prefs_tab as usize == i;
                let font = FontId::proportional(16.0);
                let g = ui.fonts_mut(|f| f.layout_no_wrap(tr(name).to_string(), font, ink));
                let r = Rect::from_min_size(Pos2::new(tx, tab_y), Vec2::new(g.size().x + 32.0, 38.0));
                if r.right() > rect.right() - 8.0 && i > 0 {
                    break;
                }
                let resp = ui.interact(r, egui::Id::unique("prefs_tab").with(i), Sense::click());
                let col = if on { ink } else { HELP };
                ui.painter().galley_with_override_text_color(Pos2::new(r.left() + 16.0, r.center().y - g.size().y * 0.5), g, col);
                if on {
                    ui.painter().line_segment([Pos2::new(r.left(), r.bottom() - 1.5), Pos2::new(r.right(), r.bottom() - 1.5)], Stroke::new(3.0, TAB_LINE));
                }
                if resp.clicked() {
                    app.ui_state.ux.prefs_tab = i as u8;
                }
                tx = r.right() + 2.0;
            }

            // Footer: Close.
            let foot = Rect::from_min_max(Pos2::new(rect.left(), rect.bottom() - 56.0), rect.max);
            let cr = Rect::from_center_size(foot.center(), Vec2::new(80.0, 38.0));
            let cresp = ui.interact(cr, egui::Id::unique("prefs_close"), Sense::click());
            let fill = if cresp.hovered() || cresp.is_pointer_button_down_on() { COMBO_BG.gamma_multiply(1.4) } else { COMBO_BG };
            ui.painter().rect(cr, CornerRadius::same(10), if dark { fill } else { ui.visuals().widgets.inactive.weak_bg_fill }, Stroke::new(1.0, if cresp.has_focus() { TAB_LINE } else { EDGE }), egui::StrokeKind::Inside);
            ui.painter().text(cr.center(), Align2::CENTER_CENTER, tr("Close"), FontId::proportional(16.0), ink);
            close |= cresp.clicked();

            // Body.
            let body = Rect::from_min_max(Pos2::new(rect.left() + 26.0, tab_y + 46.0), Pos2::new(rect.right() - 14.0, foot.top()));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(body).layout(egui::Layout::top_down(egui::Align::Min)));
            child.set_clip_rect(body);
            style_widgets(&mut child, dark);
            let tab = app.ui_state.ux.prefs_tab;
            match tab {
                4 => crate::ux::favorites_editor(app, &mut child, body.height()),
                5 => crate::ux::shortcuts_editor(app, &mut child, body.height()),
                _ => {
                    egui::ScrollArea::vertical()
                        .id_salt(("prefs_scroll", tab))
                        .max_height(body.height())
                        .auto_shrink([false, false])
                        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
                        .show(&mut child, |ui| {
                            ui.set_width(body.width() - 22.0);
                            ui.spacing_mut().item_spacing.y = 10.0;
                            match tab {
                                0 => interface_tab(app, ui),
                                1 => viewport_tab(app, ui),
                                2 => performance_tab(app, ui),
                                _ => saving_tab(app, ui),
                            }
                            ui.add_space(8.0);
                        });
                }
            }
        });
    if close {
        app.ui_state.prefs_open = false;
        app.ui_state.ux.capture = None;
    }
    crate::theme::apply(ctx, &app.prefs);
}

fn style_widgets(ui: &mut egui::Ui, dark: bool) {
    let v = &mut ui.style_mut().visuals;
    let cr = CornerRadius::same(10);
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = cr;
        if dark {
            w.bg_stroke = Stroke::new(1.0, EDGE);
        }
    }
    if dark {
        v.widgets.inactive.weak_bg_fill = COMBO_BG;
        v.widgets.inactive.bg_fill = COMBO_BG;
        v.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x2C, 0x30, 0x38);
        v.extreme_bg_color = FIELD_BG;
    }
    let s = ui.spacing_mut();
    s.scroll = egui::style::ScrollStyle { bar_width: 6.0, ..egui::style::ScrollStyle::solid() };
    s.interact_size.y = FIELD_H;
    s.button_padding = Vec2::new(12.0, 8.0);
    ui.style_mut().override_font_id = Some(FontId::proportional(16.0));
}

/// "Label | control" row: the label takes the left 45 %.
fn row<R>(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui, f32) -> R) -> R {
    let w = ui.available_width();
    let label_w = (w * 0.45).max(120.0);
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(Vec2::new(label_w, FIELD_H), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_size(Vec2::new(label_w, FIELD_H));
            ui.add(egui::Label::new(RichText::new(label).size(16.5).strong()).wrap());
        });
        let rest = (w - label_w - ui.spacing().item_spacing.x).max(80.0);
        add(ui, rest)
    })
    .inner
}

fn help(ui: &mut egui::Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).size(13.5).color(HELP)).wrap());
}

/// A number box like Godot's SpinBox (tap to type, drag to change).
fn number(ui: &mut egui::Ui, label: &str, dv: egui::DragValue<'_>) -> bool {
    row(ui, label, |ui, w| ui.add_sized([w, FIELD_H], dv).changed())
}

fn combo<T: PartialEq + Copy>(ui: &mut egui::Ui, label: &str, id: &str, value: &mut T, options: &[(T, String)]) -> bool {
    let current = options.iter().find(|(v, _)| v == value).map(|(_, n)| n.clone()).unwrap_or_default();
    let mut changed = false;
    row(ui, label, |ui, w| {
        egui::ComboBox::from_id_salt(id)
            .width(w - 16.0)
            .height(400.0)
            .selected_text(current)
            .icon(chevron)
            .show_ui(ui, |ui| {
                for (v, n) in options {
                    if ui.selectable_label(v == value, n).clicked() {
                        *value = *v;
                        changed = true;
                    }
                }
            });
    });
    changed
}

fn chevron(ui: &egui::Ui, rect: Rect, visuals: &egui::style::WidgetVisuals, _open: bool) {
    let c = rect.center();
    let s = rect.height().min(10.0) * 0.5;
    let st = Stroke::new(2.0, visuals.fg_stroke.color);
    ui.painter().line(vec![c + Vec2::new(-s, -s * 0.45), c + Vec2::new(0.0, s * 0.55), c + Vec2::new(s, -s * 0.45)], st);
}

/// Checkbox row. Unlike ATLAS 2.3, an unticked box still shows its outline.
fn check(ui: &mut egui::Ui, on: &mut bool, text: &str) -> bool {
    let ink = ui.visuals().strong_text_color();
    let font = FontId::proportional(16.5);
    let wrap = ui.available_width() - 52.0;
    let g = ui.fonts_mut(|f| f.layout(text.to_string(), font, ink, wrap));
    let h = g.size().y.max(28.0) + 8.0;
    let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), h), Sense::click());
    if resp.clicked() {
        *on = !*on;
    }
    let p = ui.painter();
    let b = Rect::from_center_size(Pos2::new(r.left() + 21.0, r.center().y), Vec2::splat(19.0));
    if *on {
        p.rect_filled(b, CornerRadius::same(4), Color32::from_rgb(0xDD, 0xDE, 0xE2));
        let st = Stroke::new(2.4, Color32::from_rgb(0x1A, 0x1B, 0x20));
        p.line(vec![b.left_center() + Vec2::new(4.0, 0.5), b.center_bottom() + Vec2::new(-1.5, -5.0), b.right_top() + Vec2::new(-4.0, 5.0)], st);
    } else {
        p.rect_stroke(b, CornerRadius::same(4), Stroke::new(1.6, HELP), egui::StrokeKind::Inside);
    }
    p.galley(Pos2::new(r.left() + 41.0, r.center().y - g.size().y * 0.5), g, ink);
    resp.clicked()
}

fn interface_tab(app: &mut App, ui: &mut egui::Ui) {
    let mut s = app.prefs.ui_scale;
    if number(ui, tr("Interface size"), egui::DragValue::new(&mut s).range(0.7..=2.0).speed(0.01).fixed_decimals(2)) {
        app.prefs.ui_scale = s;
    }
    help(ui, tr("Multiplies the scale worked out from the screen density."));
    if app.prefs.touch || cfg!(target_os = "android") {
        number(ui, tr("Touch button size"), egui::DragValue::new(&mut app.prefs.touch_button_size).range(40.0..=64.0).speed(0.5).fixed_decimals(0).suffix(" pt"));
    }
    let mut style = app.prefs.ui_style;
    let styles: Vec<_> = crate::ui::shell::UiStyle::ALL.iter().map(|s| (*s, tr(s.name()).to_string())).collect();
    if combo(ui, tr("Interface style"), "prefs_style", &mut style, &styles) {
        app.prefs.ui_style = style;
    }
    let mut lang = app.prefs.lang;
    let langs: Vec<(Lang, String)> = Lang::ALL.iter().map(|l| (*l, l.native_name().to_string())).collect();
    if combo(ui, tr("Language"), "prefs_lang", &mut lang, &langs) {
        app.prefs.lang = lang;
        atlas_core::i18n::set_lang(lang);
        app.prefs_dirty = true;
    }
    help(ui, tr("The language changes right away."));
    let mut dark = app.prefs.dark;
    if combo(ui, tr("Theme"), "prefs_theme", &mut dark, &[(true, tr("Dark").to_string()), (false, tr("Light").to_string())]) {
        app.prefs.dark = dark;
    }
    check(ui, &mut app.prefs.touch, tr("Touch mode"));
    help(ui, tr("Bigger handles, one-finger drag orbits"));
    check(ui, &mut app.prefs.toolbar_labels, tr("Button names in toolbar"));
    check(ui, &mut app.prefs.panels_left, tr("Dock panels on the left"));
    check(ui, &mut app.prefs.show_intro, tr("Show the logo animation when the app starts"));
    row(ui, tr("Start screen background"), |ui, _| {
        if ui.button(tr("Choose image…")).clicked() {
            crate::actions::Act::HomeBackground.run(app, ui.ctx());
        }
        if !app.prefs.home_bg.is_empty() && ui.button(tr("Remove")).clicked() {
            crate::actions::Act::ClearHomeBackground.run(app, ui.ctx());
        }
    });
    crate::ui_script::prefs_section(app, ui);
}

fn viewport_tab(app: &mut App, ui: &mut egui::Ui) {
    check(ui, &mut app.prefs.overlays.stats, tr("Object, vertex and face counts"));
    check(ui, &mut app.prefs.show_stats, tr("Show FPS, memory and triangles over the view"));
    check(ui, &mut app.prefs.overlays.face_orientation, tr("Face Orientation Overlay"));
    check(ui, &mut app.prefs.overlays.wire_on_top, tr("Wireframe on Top"));
    check(ui, &mut app.prefs.view_effects, tr("Show particles while editing (renders always show them)"));
    check(ui, &mut app.prefs.sharp_moving, tr("Keep full quality (no blur while orbiting or panning)"));
    let mut on = app.prefs.overlays.outline_tenths > 0;
    if check(ui, &mut on, tr("Selection outline")) {
        app.prefs.overlays.outline_tenths = if on { 16 } else { 0 };
    }
    if on {
        let mut t = app.prefs.overlays.outline_tenths as f32 / 10.0;
        if number(ui, tr("Outline width"), egui::DragValue::new(&mut t).range(0.5..=atlas_core::ux::OUTLINE_MAX as f32 / 10.0).speed(0.05).fixed_decimals(1).suffix(" px")) {
            app.prefs.overlays.outline_tenths = (t * 10.0).round() as u8;
        }
    }
}

fn performance_tab(app: &mut App, ui: &mut egui::Ui) {
    // None = automatic.
    let mut pick: Option<Profile> = if app.prefs.quality_auto { None } else { app.prefs.quality };
    let mut options = vec![(None, tr("Automatic").to_string())];
    options.extend(Profile::ALL.iter().map(|p| (Some(*p), tr(p.name()).to_string())));
    if combo(ui, tr("Quality profile"), "prefs_quality", &mut pick, &options) {
        match pick {
            None => crate::stability::redetect(app),
            Some(p) => {
                app.prefs.quality_auto = false;
                crate::stability::apply_profile(app, p);
            }
        }
    }
    let now = app.prefs.quality.unwrap_or(Profile::Balanced);
    if app.prefs.quality_auto {
        help(ui, &format!("{}: {}", tr("Now using"), tr(now.name())));
    }
    help(ui, tr("Toaster: very simple computers and phones (small view, no shadows or effects). Lightweight: smaller view and simple shadows. Balanced: everything. Advanced: no automatic limits. Renders always come out at full quality."));
    if now.settings().window_msaa != crate::platform::startup_window_msaa() {
        help(ui, tr("The smoothing of the window edges changes the next time ATLAS 3D starts."));
    }
    let mut pct = (app.prefs.view_res * 100.0).round();
    if number(ui, tr("View resolution"), egui::DragValue::new(&mut pct).range(50.0..=100.0).speed(1.0).fixed_decimals(0).suffix(" %")) {
        app.prefs.view_res = pct / 100.0;
    }
    check(ui, &mut app.prefs.auto_res, tr("Smaller view if it runs under 24 FPS"));
    check(ui, &mut app.prefs.save_battery, tr("Redraw only as often as the animation needs"));
    let mut cap = app.prefs.fps_cap;
    if combo(ui, tr("Frame rate limit"), "prefs_fps", &mut cap, &[(0, tr("No limit").to_string()), (30, "30".into()), (60, "60".into())]) {
        app.prefs.fps_cap = cap;
    }
    help(ui, &crate::stability::device_line());
    if ui.add_sized([ui.available_width(), FIELD_H], egui::Button::new(tr("Detect the recommended profile again"))).clicked() {
        crate::stability::redetect(app);
    }
    if let Some(p) = crate::stability::error_log_path() {
        help(ui, &format!("{}: {p}", tr("Error log")));
    }
}

fn saving_tab(app: &mut App, ui: &mut egui::Ui) {
    let mut on = app.prefs.autosave_min > 0;
    if check(ui, &mut on, tr("Automatic recovery save")) {
        app.prefs.autosave_min = if on { 2 } else { 0 };
    }
    if on {
        number(ui, tr("Auto-save every"), egui::DragValue::new(&mut app.prefs.autosave_min).range(1..=30).speed(0.1).suffix(" min"));
    }
    help(ui, tr("The automatic copy is kept apart and doesn't replace your project until you save."));
    if number(ui, tr("Undo steps"), egui::DragValue::new(&mut app.prefs.undo_steps).range(8..=256).speed(0.5)) {
        app.history.set_limit(app.prefs.undo_steps);
    }
    number(ui, tr("Backup copies per scene"), egui::DragValue::new(&mut app.prefs.version_keep).range(1..=50).speed(0.1));
    help(ui, &format!("{}: {}", tr("Projects folder"), crate::platform::projects_dir().display()));
}
