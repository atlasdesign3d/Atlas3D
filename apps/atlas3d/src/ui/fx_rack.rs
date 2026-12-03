//! Tactile 4-knob Sesh-style `.atlas-fx` Rack Cards + Septabee "Crack Open"
//! inspector, curated 24-effect `+ Add FX` browser, and `.atlas-fx` import/export.

use crate::app::App;
use crate::tr;
use crate::ui::icons::{self, Icon};
use crate::ui::primitives::{
    icon_button, paint_bottom_edge_line, paint_machined_surface, paint_recessed_well,
    paint_top_edge_line, secondary_button, segmented_bar_full, show_card,
};
use crate::ui::scrub::elastic_scrub;
use crate::ui::tokens::{self, radius, space, type_scale, Tokens};
use atlas_core::fx_macro::{
    builtin_catalog, ExposedKnob, FxCategory, FxInstance, FxPackage, FxPayload, KnobKind,
};
use atlas_core::look::Tonemap;
use atlas_core::modifiers::ModKind;
use atlas_core::nodes::Domain;
use atlas_core::scene::ObjId;
use eframe::egui::{self, CornerRadius, FontId, RichText, Sense, Vec2};

/// Persistent UI state for the `.atlas-fx` catalog browser.
#[derive(Clone, Debug)]
pub struct FxRackUi {
    pub browser_open: bool,
    pub browser_tab: FxCategory,
    pub search: String,
}

impl Default for FxRackUi {
    fn default() -> Self {
        Self {
            browser_open: false,
            browser_tab: FxCategory::Surface,
            search: String::new(),
        }
    }
}

fn category_icon(cat: FxCategory) -> Icon {
    match cat {
        FxCategory::Surface => Icon::Material,
        FxCategory::Geometry => Icon::Modifiers,
        FxCategory::PostFx => Icon::Fx,
        FxCategory::Generator => Icon::Nodes,
        FxCategory::Composite => Icon::Sliders,
    }
}

/// Render the `+ Add FX` button with a button-anchored curated catalog popover.
pub fn add_fx_popover_button(
    app: &mut App,
    ui: &mut egui::Ui,
    id_salt: &str,
    default_tab: FxCategory,
) {
    let t = tokens::of(ui);
    let label = format!("+ {}", tr("Add FX"));
    let mut picked: Option<FxPackage> = None;
    let mut do_import = false;

    ui.push_id(id_salt, |ui| {
        ui.menu_button(RichText::new(label).color(t.accent), |ui| {
            ui.set_min_width(280.0);
            ui.set_max_width(340.0);
            let tab_id = ui.make_persistent_id(("fx_pop_tab", id_salt));
            let mut tab = ui.data_mut(|d| d.get_temp::<FxCategory>(tab_id)).unwrap_or(default_tab);
            if let Some(pkg) = catalog_picker_ui(ui, &mut tab, &mut app.fx_ui.search, &mut do_import)
            {
                picked = Some(pkg);
                ui.close();
            }
            ui.data_mut(|d| d.insert_temp(tab_id, tab));
        });
    });

    if let Some(pkg) = picked {
        app.add_fx_package(pkg);
    } else if do_import {
        app.import_fx_from_disk();
    }
}

/// Floating FX Catalog window opened via `Act::AddFx` (F3 search or menus).
pub fn browser_window(app: &mut App, ctx: &egui::Context) {
    if !app.fx_ui.browser_open {
        return;
    }
    let mut open = true;
    let mut picked: Option<FxPackage> = None;
    let mut do_import = false;

    egui::Window::new(tr("FX Catalog"))
        .open(&mut open)
        .default_size([360.0, 440.0])
        .min_size([300.0, 320.0])
        .show(ctx, |ui| {
            let mut tab = app.fx_ui.browser_tab;
            if let Some(pkg) =
                catalog_picker_ui(ui, &mut tab, &mut app.fx_ui.search, &mut do_import)
            {
                picked = Some(pkg);
            }
            app.fx_ui.browser_tab = tab;
        });

    if let Some(pkg) = picked {
        app.add_fx_package(pkg);
        open = false;
    } else if do_import {
        app.import_fx_from_disk();
    }
    app.fx_ui.browser_open = open;
}

fn catalog_picker_ui(
    ui: &mut egui::Ui,
    tab: &mut FxCategory,
    search: &mut String,
    do_import: &mut bool,
) -> Option<FxPackage> {
    let t = tokens::of(ui);
    let row_h = tokens::row_height(ui);
    let tabs = FxCategory::BROWSER_TABS;
    let labels: Vec<&str> = tabs.iter().map(|c| tr(c.name())).collect();
    let mut idx = tabs.iter().position(|c| *c == *tab).unwrap_or(0);
    if segmented_bar_full(ui, "fx_cat_tabs", &labels, &mut idx, row_h) {
        *tab = tabs[idx];
    }
    ui.add_space(space::XS);
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(search)
                .hint_text(tr("Filter effects..."))
                .desired_width((ui.available_width() - 96.0).max(110.0)),
        );
        if secondary_button(ui, Some(Icon::FolderPlus), tr("Import"), Vec2::new(88.0, row_h))
            .on_hover_text(tr("Import .atlas-fx..."))
            .clicked()
        {
            *do_import = true;
        }
    });
    ui.add_space(space::XS);

    let q = search.trim().to_lowercase();
    let catalog = builtin_catalog();
    let mut chosen = None;

    egui::ScrollArea::vertical().max_height(310.0).show(ui, |ui| {
        for pkg in catalog {
            let cat_match = !q.is_empty() || pkg.category == *tab;
            let text_match = q.is_empty()
                || pkg.name.to_lowercase().contains(&q)
                || pkg.description.to_lowercase().contains(&q)
                || pkg.tags.iter().any(|tg| tg.to_lowercase().contains(&q));
            if !cat_match || !text_match {
                continue;
            }
            let (rect, resp) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::click());
            let fill = if resp.hovered() { t.bg_hover } else { t.bg_elevated };
            let stroke = if resp.hovered() { t.accent } else { t.hairline };
            paint_machined_surface(
                ui.painter(),
                rect,
                CornerRadius::same(radius::CTRL),
                fill,
                stroke,
                false,
                &t,
            );
            let icon_rect = egui::Rect::from_center_size(
                egui::Pos2::new(rect.left() + 18.0, rect.center().y),
                Vec2::splat(16.0),
            );
            icons::paint(ui.painter(), icon_rect, category_icon(pkg.category), t.accent);

            let title_pos = egui::Pos2::new(rect.left() + 34.0, rect.top() + 13.0);
            ui.painter().text(
                title_pos,
                egui::Align2::LEFT_CENTER,
                &pkg.name,
                tokens::font_semibold(type_scale::BODY),
                t.ink_primary,
            );
            let desc_pos = egui::Pos2::new(rect.left() + 34.0, rect.top() + 30.0);
            let desc = if pkg.description.chars().count() > 46 {
                let truncated: String = pkg.description.chars().take(43).collect();
                format!("{truncated}...")
            } else {
                pkg.description.clone()
            };
            ui.painter().text(
                desc_pos,
                egui::Align2::LEFT_CENTER,
                desc,
                FontId::proportional(type_scale::META),
                t.ink_muted,
            );
            let knob_tag = format!("{}k", pkg.featured_knobs().len());
            ui.painter().text(
                egui::Pos2::new(rect.right() - 10.0, rect.top() + 13.0),
                egui::Align2::RIGHT_CENTER,
                knob_tag,
                FontId::monospace(type_scale::META),
                t.ink_muted,
            );
            if resp.clicked() {
                chosen = Some(pkg.clone());
            }
            ui.add_space(space::XS);
        }
    });

    chosen
}

/// Object-scoped FX Rack rendered inside the Modifiers tab (Desktop + Mobile Deep Sheet).
pub fn object_fx_rack(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    let Some(o) = app.scene.get(id) else { return };
    if o.fx_rack.is_empty() {
        return;
    }
    let t = tokens::of(ui);
    let mut rack = o.fx_rack.clone();
    let mut remove_idx: Option<usize> = None;
    let mut promote_idx: Option<usize> = None;
    let mut open_nodes_req: Option<(usize, Domain)> = None;
    let mut export_pkg: Option<FxPackage> = None;
    let mut run_gen_fx: Option<FxInstance> = None;
    let mut surface_dirty = false;
    let mut changed = false;

    ui.add_space(space::XS);
    ui.horizontal(|ui| {
        let (ir, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
        icons::paint(ui.painter(), ir, Icon::Fx, t.accent);
        ui.label(
            RichText::new(tr("FX Rack"))
                .font(tokens::font_semibold(type_scale::META))
                .color(t.ink_secondary),
        );
    });
    ui.add_space(space::XS);

    for (idx, fx) in rack.iter_mut().enumerate() {
        let act = render_fx_card(ui, &t, ("obj_fx", id, idx), fx, true);
        if act.changed {
            changed = true;
            if fx.package.category == FxCategory::Surface
                || matches!(fx.package.payload, FxPayload::MaterialGraph(_))
            {
                surface_dirty = true;
            }
        }
        if act.remove {
            remove_idx = Some(idx);
        }
        if act.promote_modifiers {
            promote_idx = Some(idx);
        }
        if let Some(dom) = act.open_nodes {
            open_nodes_req = Some((idx, dom));
        }
        if act.export {
            export_pkg = Some(fx.package.clone());
        }
        if act.run_generator {
            run_gen_fx = Some(fx.clone());
        }
        ui.add_space(space::XS);
    }

    if let Some(idx) = promote_idx {
        if let Some(fx) = rack.get(idx) {
            let promoted = fx.apply_fx_to_modifiers(&[]);
            if !promoted.is_empty() {
                if let Some(o) = app.scene.get_mut(id) {
                    o.modifiers.extend(promoted);
                }
                rack.remove(idx);
                changed = true;
                app.toast(tr("Promoted FX modifiers to stack"));
            }
        }
    } else if let Some(idx) = remove_idx {
        let was_surface = rack.get(idx).is_some_and(|f| {
            f.package.category == FxCategory::Surface
                || matches!(f.package.payload, FxPayload::MaterialGraph(_))
                || f.has_material_bindings()
        });
        rack.remove(idx);
        changed = true;
        if was_surface {
            surface_dirty = true;
        }
    }

    if changed {
        if let Some(o) = app.scene.get_mut(id) {
            o.fx_rack = rack;
        }
        if surface_dirty {
            app.sync_object_surface_fx(id);
        }
        app.eval.remove(&id);
        app.label("FX Rack");
    }

    if let Some((idx, domain)) = open_nodes_req {
        crate::ui_nodes::open_fx_graph(app, id, idx, domain);
    }
    if let Some(pkg) = export_pkg {
        app.export_fx_to_disk(&pkg);
    }
    if let Some(fx) = run_gen_fx {
        app.run_generator_fx(&fx);
    }
}

/// Scene-wide Look / PostFX Rack rendered inside the Scene / Render Look section.
pub fn scene_fx_rack(app: &mut App, ui: &mut egui::Ui) {
    let t = tokens::of(ui);
    ui.add_space(space::XS);
    ui.horizontal(|ui| {
        let (ir, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
        icons::paint(ui.painter(), ir, Icon::Fx, t.accent);
        ui.label(
            RichText::new(tr("Look FX Rack"))
                .font(tokens::font_semibold(type_scale::META))
                .color(t.ink_secondary),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            add_fx_popover_button(app, ui, "scene_look_fx_add", FxCategory::PostFx);
        });
    });

    if app.scene.fx_rack.is_empty() {
        return;
    }

    let mut rack = app.scene.fx_rack.clone();
    let mut remove_idx: Option<usize> = None;
    let mut export_pkg: Option<FxPackage> = None;
    let mut changed = false;

    ui.add_space(space::XS);
    for (idx, fx) in rack.iter_mut().enumerate() {
        let act = render_fx_card(ui, &t, ("scene_fx", idx), fx, false);
        if act.changed {
            changed = true;
        }
        if act.remove {
            remove_idx = Some(idx);
        }
        if act.export {
            export_pkg = Some(fx.package.clone());
        }
        ui.add_space(space::XS);
    }

    if let Some(idx) = remove_idx {
        rack.remove(idx);
        changed = true;
    }

    if changed {
        app.scene.fx_rack = rack;
        app.label("Look FX");
    }
    if let Some(pkg) = export_pkg {
        app.export_fx_to_disk(&pkg);
    }
}

#[derive(Default)]
struct CardAction {
    changed: bool,
    remove: bool,
    promote_modifiers: bool,
    open_nodes: Option<Domain>,
    export: bool,
    run_generator: bool,
}

fn render_fx_card(
    ui: &mut egui::Ui,
    t: &Tokens,
    id_salt: impl std::hash::Hash + std::fmt::Debug + Copy,
    fx: &mut FxInstance,
    is_object_card: bool,
) -> CardAction {
    let mut act = CardAction::default();
    let row_h = tokens::row_height(ui);
    let touch = tokens::is_touch(ui);
    let btn_sz = Vec2::new(if touch { 34.0 } else { 24.0 }, row_h);

    show_card(ui, t, |ui| {
        // Card header: category icon + FX name + enable + Crack Open + remove.
        ui.horizontal(|ui| {
            let (ir, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
            let ic_col = if fx.enabled { t.accent } else { t.ink_muted };
            icons::paint(ui.painter(), ir, category_icon(fx.package.category), ic_col);

            let title_col = if fx.enabled { t.ink_primary } else { t.ink_muted };
            ui.label(
                RichText::new(&fx.package.name)
                    .font(tokens::font_semibold(type_scale::BODY))
                    .color(title_col),
            );

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icon_button(ui, Some(Icon::Trash), "", false, btn_sz)
                    .on_hover_text(tr("Remove"))
                    .clicked()
                {
                    act.remove = true;
                }
                if icon_button(ui, Some(Icon::Sliders), "", fx.cracked_open, btn_sz)
                    .on_hover_text(tr("Crack Open"))
                    .clicked()
                {
                    fx.cracked_open = !fx.cracked_open;
                    if fx.cracked_open {
                        fx.sync_values_into_payload();
                    }
                    act.changed = true;
                }
                let eye = if fx.enabled { Icon::Eye } else { Icon::EyeOff };
                if icon_button(ui, Some(eye), "", fx.enabled, btn_sz)
                    .on_hover_text(tr("Toggle FX"))
                    .clicked()
                {
                    fx.enabled = !fx.enabled;
                    act.changed = true;
                }
            });
        });

        ui.add_space(space::XS);

        // Sesh Surface: only 3-4 featured knobs when collapsed; all knobs when Cracked Open.
        let knobs: Vec<ExposedKnob> = if fx.cracked_open {
            fx.package.knobs.clone()
        } else {
            fx.package.knobs.iter().filter(|k| k.featured).take(4).cloned().collect()
        };

        for knob in &knobs {
            if render_knob_row(ui, t, (id_salt, &knob.id), fx, knob, fx.cracked_open) {
                fx.sync_values_into_payload();
                act.changed = true;
            }
        }

        // Quick Run button for Generator cards even in collapsed Sesh mode.
        if !fx.cracked_open && fx.rhai_source().is_some() {
            ui.add_space(space::XS);
            if secondary_button(
                ui,
                Some(Icon::Play),
                tr("Run Generator"),
                Vec2::new(ui.available_width(), row_h),
            )
            .clicked()
            {
                act.run_generator = true;
            }
        }

        // Septabee Ceiling: Cracked-Open payload inspector & controls.
        if fx.cracked_open {
            ui.add_space(space::XS);
            // Recessed header badge showing the cracked-open engine plane.
            let (hdr_rect, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::hover());
            paint_recessed_well(
                ui.painter(),
                hdr_rect,
                CornerRadius::same(radius::CTRL),
                t.bg_well,
                t.hairline,
                t,
            );
            ui.painter().text(
                egui::Pos2::new(hdr_rect.left() + 8.0, hdr_rect.center().y),
                egui::Align2::LEFT_CENTER,
                tr("Internal Engine"),
                tokens::font_semibold(type_scale::META),
                t.accent,
            );
            ui.add_space(space::XS);

            let inner_resp = egui::Frame::NONE
                .fill(t.bg_well)
                .stroke(egui::Stroke::new(1.0, t.hairline))
                .corner_radius(CornerRadius::same(radius::CTRL))
                .inner_margin(egui::Margin::same(space::SM as i8))
                .show(ui, |ui| {
                    render_cracked_payload(ui, t, id_salt, fx, is_object_card, &mut act);
                });
            let ir = inner_resp.response.rect;
            paint_top_edge_line(ui.painter(), ir, radius::CTRL, radius::CTRL, 1.5, t.well_inset_top);
            paint_bottom_edge_line(
                ui.painter(),
                ir,
                radius::CTRL,
                radius::CTRL,
                1.5,
                t.well_rim_bottom,
            );
            ui.add_space(space::XS);
            ui.horizontal(|ui| {
                if secondary_button(
                    ui,
                    Some(Icon::Save),
                    tr("Export .atlas-fx..."),
                    Vec2::new(0.0, row_h),
                )
                .clicked()
                {
                    act.export = true;
                }
                if is_object_card && matches!(fx.package.payload, FxPayload::ModifierStack(_))
                    && secondary_button(
                        ui,
                        Some(Icon::ArrowRight),
                        tr("Promote to Stack"),
                        Vec2::new(0.0, row_h),
                    )
                    .clicked()
                {
                    act.promote_modifiers = true;
                }
            });
        }
    });

    act
}

fn render_knob_row(
    ui: &mut egui::Ui,
    t: &Tokens,
    id_salt: impl std::hash::Hash + std::fmt::Debug + Copy,
    fx: &mut FxInstance,
    knob: &ExposedKnob,
    show_unlock_btn: bool,
) -> bool {
    let mut changed = false;
    let row_h = tokens::row_height(ui);
    let unlocked = fx.is_unlocked(&knob.id);

    match &knob.kind {
        KnobKind::Float | KnobKind::Int => {
            let mut v = fx.get_scalar(&knob.id);
            let lo = if unlocked && knob.allow_unclamped {
                knob.hard_min.unwrap_or(knob.soft_min - (knob.soft_max - knob.soft_min).abs().max(1.0))
            } else {
                knob.soft_min
            };
            let hi = if unlocked && knob.allow_unclamped {
                knob.hard_max.unwrap_or(knob.soft_max + (knob.soft_max - knob.soft_min).abs().max(1.0))
            } else {
                knob.soft_max
            };
            let step = if matches!(knob.kind, KnobKind::Int) {
                1.0
            } else {
                ((knob.soft_max - knob.soft_min).abs() * 0.01).clamp(0.001, 0.1)
            };
            ui.horizontal(|ui| {
                let extra = if show_unlock_btn && knob.allow_unclamped { 28.0 } else { 0.0 };
                let avail = (ui.available_width() - extra).max(100.0);
                let resp = crate::ui::scrub::elastic_scrub_w(
                    ui,
                    id_salt,
                    &knob.label,
                    &mut v,
                    lo,
                    hi,
                    step,
                    if unlocked { " *" } else { "" },
                    false,
                    Some(avail),
                );
                if resp.double_clicked() && knob.allow_unclamped {
                    fx.toggle_unlock(&knob.id);
                    changed = true;
                }
                if resp.changed() {
                    fx.set_scalar(&knob.id, v);
                    changed = true;
                }
                if show_unlock_btn && knob.allow_unclamped {
                    let ic = if unlocked { Icon::Unlock } else { Icon::Lock };
                    if icon_button(ui, Some(ic), "", unlocked, Vec2::new(24.0, row_h))
                        .on_hover_text(tr("Unlock knob range"))
                        .clicked()
                    {
                        fx.toggle_unlock(&knob.id);
                        changed = true;
                    }
                }
            });
        }
        KnobKind::ColorRgb => {
            let cur = fx.get_value(&knob.id);
            let mut rgb = [cur[0], cur[1], cur[2]];
            ui.horizontal(|ui| {
                ui.label(RichText::new(&knob.label).size(type_scale::BODY).color(t.ink_secondary));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.color_edit_button_rgb(&mut rgb).changed() {
                        fx.set_color(&knob.id, rgb);
                        changed = true;
                    }
                });
            });
        }
        KnobKind::Toggle => {
            let mut on = fx.get_scalar(&knob.id) >= 0.5;
            if ui.checkbox(&mut on, &knob.label).changed() {
                fx.set_scalar(&knob.id, if on { 1.0 } else { 0.0 });
                changed = true;
            }
        }
        KnobKind::Choice(opts) => {
            if !opts.is_empty() {
                let mut cur = (fx.get_scalar(&knob.id).round().max(0.0) as usize).min(opts.len() - 1);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&knob.label).size(type_scale::BODY).color(t.ink_secondary));
                    egui::ComboBox::from_id_salt(id_salt)
                        .selected_text(&opts[cur])
                        .show_ui(ui, |ui| {
                            for (i, opt) in opts.iter().enumerate() {
                                if ui.selectable_value(&mut cur, i, opt).changed() {
                                    fx.set_scalar(&knob.id, cur as f32);
                                    changed = true;
                                }
                            }
                        });
                });
            }
        }
    }
    changed
}

fn render_cracked_payload(
    ui: &mut egui::Ui,
    t: &Tokens,
    id_salt: impl std::hash::Hash + std::fmt::Debug + Copy,
    fx: &mut FxInstance,
    is_object_card: bool,
    act: &mut CardAction,
) {
    let row_h = tokens::row_height(ui);
    match &mut fx.package.payload {
        FxPayload::MaterialGraph(g) => {
            ui.label(
                RichText::new(format!(
                    "{}: {} {} / {} {}",
                    tr("Material Graph"),
                    g.nodes.len(),
                    tr("nodes"),
                    g.links.len(),
                    tr("links")
                ))
                .font(FontId::monospace(type_scale::META))
                .color(t.ink_muted),
            );
            if is_object_card {
                ui.add_space(space::XS);
                if secondary_button(
                    ui,
                    Some(Icon::Nodes),
                    tr("Open in Node Editor"),
                    Vec2::new(ui.available_width(), row_h),
                )
                .clicked()
                {
                    act.open_nodes = Some(Domain::Material);
                }
            }
        }
        FxPayload::GeometryGraph(g) => {
            ui.label(
                RichText::new(format!(
                    "{}: {} {} / {} {}",
                    tr("Geometry Graph"),
                    g.nodes.len(),
                    tr("nodes"),
                    g.links.len(),
                    tr("links")
                ))
                .font(FontId::monospace(type_scale::META))
                .color(t.ink_muted),
            );
            if is_object_card {
                ui.add_space(space::XS);
                if secondary_button(
                    ui,
                    Some(Icon::Nodes),
                    tr("Open in Node Editor"),
                    Vec2::new(ui.available_width(), row_h),
                )
                .clicked()
                {
                    act.open_nodes = Some(Domain::Geometry);
                }
            }
        }
        FxPayload::ModifierStack(mods) => {
            let mut mod_edits: Vec<(usize, &'static str, f32)> = Vec::new();
            for (mi, m) in mods.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    if ui.checkbox(&mut m.enabled, tr(m.kind.name())).changed() {
                        act.changed = true;
                    }
                });
                match &mut m.kind {
                    ModKind::Bevel { width, segments, profile } => {
                        if elastic_scrub(ui, (id_salt, "bev_w", mi), tr("Width"), width, 0.0, 0.5, 0.005, "", false).changed() {
                            mod_edits.push((mi, "width", *width));
                            act.changed = true;
                        }
                        let mut seg = *segments as f32;
                        if elastic_scrub(ui, (id_salt, "bev_s", mi), tr("Segments"), &mut seg, 1.0, 8.0, 1.0, "", false).changed() {
                            *segments = seg.round().clamp(1.0, 8.0) as u32;
                            mod_edits.push((mi, "segments", *segments as f32));
                            act.changed = true;
                        }
                        if elastic_scrub(ui, (id_salt, "bev_p", mi), tr("Profile"), profile, 0.0, 1.0, 0.01, "", false).changed() {
                            mod_edits.push((mi, "profile", *profile));
                            act.changed = true;
                        }
                    }
                    ModKind::Solidify { thickness } => {
                        if elastic_scrub(ui, (id_salt, "sol_t", mi), tr("Thickness"), thickness, 0.002, 1.0, 0.005, "", false).changed() {
                            mod_edits.push((mi, "thickness", *thickness));
                            act.changed = true;
                        }
                    }
                    ModKind::Smooth { factor, iterations } => {
                        if elastic_scrub(ui, (id_salt, "sm_f", mi), tr("Factor"), factor, 0.0, 1.0, 0.01, "", false).changed() {
                            mod_edits.push((mi, "factor", *factor));
                            act.changed = true;
                        }
                        let mut it = *iterations as f32;
                        if elastic_scrub(ui, (id_salt, "sm_i", mi), tr("Iterations"), &mut it, 0.0, 16.0, 1.0, "", false).changed() {
                            *iterations = it.round().clamp(0.0, 16.0) as u32;
                            mod_edits.push((mi, "iterations", *iterations as f32));
                            act.changed = true;
                        }
                    }
                    ModKind::Displace { strength, scale, .. } => {
                        if elastic_scrub(ui, (id_salt, "dp_s", mi), tr("Strength"), strength, 0.0, 2.0, 0.01, "", false).changed() {
                            mod_edits.push((mi, "strength", *strength));
                            act.changed = true;
                        }
                        if elastic_scrub(ui, (id_salt, "dp_sc", mi), tr("Scale"), scale, 0.1, 10.0, 0.05, "", false).changed() {
                            mod_edits.push((mi, "scale", *scale));
                            act.changed = true;
                        }
                    }
                    ModKind::Wireframe { thickness, depth } => {
                        if elastic_scrub(ui, (id_salt, "wf_t", mi), tr("Thickness"), thickness, 0.002, 0.5, 0.005, "", false).changed() {
                            mod_edits.push((mi, "thickness", *thickness));
                            act.changed = true;
                        }
                        if elastic_scrub(ui, (id_salt, "wf_d", mi), tr("Depth"), depth, 0.0, 0.5, 0.005, "", false).changed() {
                            mod_edits.push((mi, "depth", *depth));
                            act.changed = true;
                        }
                    }
                    ModKind::Wave { height, width, speed } => {
                        if elastic_scrub(ui, (id_salt, "wv_h", mi), tr("Height"), height, 0.0, 2.0, 0.01, "", false).changed() {
                            mod_edits.push((mi, "height", *height));
                            act.changed = true;
                        }
                        if elastic_scrub(ui, (id_salt, "wv_w", mi), tr("Width"), width, 0.1, 8.0, 0.05, "", false).changed() {
                            mod_edits.push((mi, "width", *width));
                            act.changed = true;
                        }
                        if elastic_scrub(ui, (id_salt, "wv_sp", mi), tr("Speed"), speed, 0.0, 3.0, 0.02, "", false).changed() {
                            mod_edits.push((mi, "speed", *speed));
                            act.changed = true;
                        }
                    }
                    ModKind::Subdivision { levels, .. } => {
                        let mut lv = *levels as f32;
                        if elastic_scrub(ui, (id_salt, "sub_l", mi), tr("Levels"), &mut lv, 0.0, 4.0, 1.0, "", false).changed() {
                            *levels = lv.round().clamp(0.0, 4.0) as u32;
                            mod_edits.push((mi, "levels", *levels as f32));
                            act.changed = true;
                        }
                    }
                    _ => {}
                }
            }
            for (mi, field, val) in mod_edits {
                fx.sync_from_cracked_modifier(mi, field, val);
            }
        }
        FxPayload::LookRecipe(patch) => {
            let mut tm = patch.tonemap.unwrap_or(Tonemap::AgX);
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Tonemap")).size(type_scale::META).color(t.ink_secondary));
                egui::ComboBox::from_id_salt((id_salt, "look_tm"))
                    .selected_text(tr(tm.name()))
                    .show_ui(ui, |ui| {
                        for cand in Tonemap::ALL {
                            if ui.selectable_value(&mut tm, cand, tr(cand.name())).changed() {
                                patch.tonemap = Some(tm);
                                act.changed = true;
                            }
                        }
                    });
            });
            let mut bloom = patch.bloom.unwrap_or(false);
            if ui.checkbox(&mut bloom, tr("Bloom")).changed() {
                patch.bloom = Some(bloom);
                act.changed = true;
            }
            let mut fog = patch.fog.unwrap_or(false);
            if ui.checkbox(&mut fog, tr("Fog")).changed() {
                patch.fog = Some(fog);
                act.changed = true;
            }
            let mut grain = patch.grain.unwrap_or(false);
            if ui.checkbox(&mut grain, tr("Grain")).changed() {
                patch.grain = Some(grain);
                act.changed = true;
            }
        }
        FxPayload::RhaiGenerator { source } => {
            ui.label(RichText::new(tr("Rhai Generator Script")).size(type_scale::META).color(t.ink_muted));
            let resp = ui.add(
                egui::TextEdit::multiline(source)
                    .font(FontId::monospace(type_scale::META))
                    .desired_rows(5)
                    .desired_width(ui.available_width()),
            );
            if resp.changed() {
                act.changed = true;
            }
            ui.add_space(space::XS);
            if secondary_button(
                ui,
                Some(Icon::Play),
                tr("Run Generator"),
                Vec2::new(ui.available_width(), row_h),
            )
            .clicked()
            {
                act.run_generator = true;
            }
        }
        FxPayload::Composite(items) => {
            ui.label(
                RichText::new(format!("{}: {}", tr("Composite Layers"), items.len()))
                    .font(FontId::monospace(type_scale::META))
                    .color(t.ink_muted),
            );
        }
    }
}
