//! Tactile 4-knob Sesh-style `.atlas-fx` Rack Cards + Septabee "Crack Open"
//! inspector, curated 24-effect `+ Add FX` browser, and `.atlas-fx` import/export.

use crate::app::App;
use crate::platform;
use crate::tr;
use crate::ui::icons::{self, Icon};
use crate::ui::primitives::{
    disclosure, hairline_sep, icon_button, paint_bottom_edge_line, paint_machined_surface,
    paint_recessed_well, paint_top_edge_line, primary_cta, secondary_button, segmented_bar_full,
    show_card,
};
use crate::ui::scrub::elastic_scrub;
use crate::ui::tokens::{self, radius, space, type_scale, Tokens};
use atlas_core::fx_macro::{
    bindable_targets_for_payload, builtin_catalog, fx_package_from_instance, package_blank_rhai,
    package_from_look, package_from_material, package_from_modifiers, slugify_fx_id, BindingTarget,
    ExposedKnob, FxCategory, FxInstance, FxPackage, FxPayload, KnobBinding, KnobKind,
};
use atlas_core::look::Tonemap;
use atlas_core::modifiers::ModKind;
use atlas_core::nodes::Domain;
use atlas_core::scene::ObjId;
use eframe::egui::{self, CornerRadius, FontId, RichText, Sense, Vec2};
use std::path::{Path, PathBuf};

/// Filter tab inside the `+ Add FX` catalog browser.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum CatalogTab {
    Category(FxCategory),
    MyEffects,
}

impl Default for CatalogTab {
    fn default() -> Self {
        Self::Category(FxCategory::Surface)
    }
}

/// Cached user-authored `.atlas-fx` file stored in `<data>/fx/`.
#[derive(Clone, Debug)]
pub struct UserFxEntry {
    pub path: PathBuf,
    pub package: FxPackage,
}

/// Starting point template inside the In-App Effect Maker.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum FxMakerSource {
    #[default]
    Material,
    Modifiers,
    Look,
    Rhai,
}

/// Interactive state for the Sesh.fm-simple In-App Effect Maker.
#[derive(Clone, Debug)]
pub struct FxMakerState {
    pub open: bool,
    pub source: FxMakerSource,
    pub draft: FxInstance,
    pub expanded_knob: Option<usize>,
    pub rhai_error: Option<String>,
}

impl Default for FxMakerState {
    fn default() -> Self {
        Self {
            open: false,
            source: FxMakerSource::Material,
            draft: FxInstance::from_package(package_blank_rhai("Custom Effect")),
            expanded_knob: Some(0),
            rhai_error: None,
        }
    }
}

/// Persistent UI state for the `.atlas-fx` catalog browser, local FX library, and Effect Maker.
#[derive(Clone, Debug)]
pub struct FxRackUi {
    pub browser_open: bool,
    pub browser_tab: CatalogTab,
    pub search: String,
    pub user_fx: Vec<UserFxEntry>,
    pub user_fx_loaded: bool,
    pub maker: FxMakerState,
}

impl Default for FxRackUi {
    fn default() -> Self {
        Self {
            browser_open: false,
            browser_tab: CatalogTab::Category(FxCategory::Surface),
            search: String::new(),
            user_fx: Vec::new(),
            user_fx_loaded: false,
            maker: FxMakerState::default(),
        }
    }
}

impl FxRackUi {
    /// Load cached user effects from `<data>/fx/` on first access.
    pub fn ensure_user_fx(&mut self) {
        if !self.user_fx_loaded {
            self.refresh_user_fx();
        }
    }

    /// Re-scan `<data>/fx/` after saving, importing, or deleting a user effect.
    pub fn refresh_user_fx(&mut self) {
        self.user_fx = list_user_fx_packages();
        self.user_fx_loaded = true;
    }
}

/// List all valid user-authored `.atlas-fx` packages inside `dir`.
pub fn list_user_fx_packages_in(dir: &Path) -> Vec<UserFxEntry> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    for ent in rd.flatten() {
        let path = ent.path();
        if path.extension().and_then(|e| e.to_str()) != Some("atlas-fx") {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        if let Ok(mut pkg) = FxPackage::from_json(&raw) {
            pkg.builtin = false;
            entries.push(UserFxEntry { path, package: pkg });
        }
    }
    entries.sort_by_key(|a| a.package.name.to_lowercase());
    entries
}

/// Persist a user `.atlas-fx` package inside `dir` as `<slug>.atlas-fx`.
pub fn save_user_fx_package_in(dir: &Path, pkg: &FxPackage) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("Failed to create FX library folder: {e}"))?;
    let mut clean = pkg.clone();
    clean.builtin = false;
    if clean.name.trim().is_empty() {
        clean.name = "Custom Effect".into();
    }
    let slug = slugify_fx_id(&clean.name);
    if clean.id.trim().is_empty() {
        clean.id = format!("user.{}.{slug}", clean.category.name().to_ascii_lowercase());
    }
    let json = clean.to_json_pretty()?;
    let path = dir.join(format!("{slug}.atlas-fx"));
    std::fs::write(&path, json).map_err(|e| format!("Failed to write {}: {e}", path.display()))?;
    Ok(path)
}

/// Remove a user-authored `.atlas-fx` file from disk.
pub fn delete_user_fx_package_at(path: &Path) -> Result<(), String> {
    std::fs::remove_file(path).map_err(|e| format!("Failed to delete {}: {e}", path.display()))
}

/// List cached/disk user `.atlas-fx` packages from the app's `<data>/fx/` folder.
pub fn list_user_fx_packages() -> Vec<UserFxEntry> {
    list_user_fx_packages_in(&platform::fx_library_dir())
}

/// Save a user `.atlas-fx` package to `<data>/fx/<slug>.atlas-fx`.
pub fn save_user_fx_package(pkg: &FxPackage) -> Result<PathBuf, String> {
    save_user_fx_package_in(&platform::fx_library_dir(), pkg)
}

/// Delete a user `.atlas-fx` package from `<data>/fx/`.
pub fn delete_user_fx_package(path: &Path) -> Result<(), String> {
    delete_user_fx_package_at(path)
}

/// Snapshot the current scene/selection into the Effect Maker for `source`.
pub fn init_maker_draft(app: &App, source: FxMakerSource) -> FxInstance {
    let pkg = match source {
        FxMakerSource::Material => {
            let (name, mat, graph) = app
                .active_object()
                .map(|o| {
                    let g = o.material.nodes.as_ref().or_else(|| {
                        o.fx_rack.iter().rev().find_map(|fx| {
                            if let FxPayload::MaterialGraph(g) = &fx.package.payload {
                                Some(g)
                            } else {
                                None
                            }
                        })
                    });
                    (format!("{} Surface", o.name), o.material.clone(), g.cloned())
                })
                .unwrap_or_else(|| ("Custom Surface".into(), atlas_core::scene::Material::default(), None));
            package_from_material(&name, &mat, graph.as_ref())
        }
        FxMakerSource::Modifiers => {
            let (name, mods) = app
                .active_object()
                .map(|o| (format!("{} Mod FX", o.name), o.effective_modifiers()))
                .unwrap_or_else(|| ("Custom Geometry FX".into(), Vec::new()));
            package_from_modifiers(&name, &mods)
        }
        FxMakerSource::Look => package_from_look("Custom Look", &app.scene.effective_look()),
        FxMakerSource::Rhai => package_blank_rhai("Custom Generator"),
    };
    FxInstance::from_package(pkg)
}

/// Open the In-App Effect Maker seeded from the chosen starting point.
pub fn open_maker(app: &mut App, source: FxMakerSource) {
    let draft = init_maker_draft(app, source);
    app.fx_ui.maker.source = source;
    app.fx_ui.maker.draft = draft;
    app.fx_ui.maker.expanded_knob = if app.fx_ui.maker.draft.package.knobs.is_empty() {
        None
    } else {
        Some(0)
    };
    app.fx_ui.maker.rhai_error = None;
    app.fx_ui.maker.open = true;
}

/// Outcome of rendering the catalog picker UI.
#[derive(Default)]
pub(crate) struct CatalogAction {
    pub picked: Option<FxPackage>,
    pub do_import: bool,
    pub do_create: bool,
    pub delete_user: Option<PathBuf>,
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
    if crate::ui::shell::is_touch_ui(ui.ctx()) {
        let row_h = tokens::row_height(ui);
        if secondary_button(ui, Some(Icon::Fx), tr("Add FX"), Vec2::new(0.0, row_h)).clicked() {
            crate::ui::mobile_menu::toggle(ui.ctx(), crate::ui::mobile_menu::MenuKind::AddFx(default_tab));
        }
        return;
    }
    let label = format!("+ {}", tr("Add FX"));
    let mut act = CatalogAction::default();
    let default_maker_src = maker_source_for_category(default_tab);

    ui.push_id(id_salt, |ui| {
        ui.menu_button(RichText::new(label).color(t.accent), |ui| {
            app.fx_ui.ensure_user_fx();
            ui.set_min_width(310.0);
            ui.set_max_width(360.0);
            let tab_id = ui.make_persistent_id(("fx_pop_tab_v2", id_salt));
            let mut tab = ui
                .data_mut(|d| d.get_temp::<CatalogTab>(tab_id))
                .unwrap_or(CatalogTab::Category(default_tab));
            let res = catalog_picker_ui(ui, &mut tab, &mut app.fx_ui.search, &app.fx_ui.user_fx);
            if res.picked.is_some() || res.do_create || res.do_import {
                ui.close();
            }
            act = res;
            ui.data_mut(|d| d.insert_temp(tab_id, tab));
        });
    });

    handle_catalog_action(app, act, default_maker_src);
}

pub(crate) fn maker_source_for_category(cat: FxCategory) -> FxMakerSource {
    match cat {
        FxCategory::Surface => FxMakerSource::Material,
        FxCategory::Geometry | FxCategory::Composite => FxMakerSource::Modifiers,
        FxCategory::PostFx => FxMakerSource::Look,
        FxCategory::Generator => FxMakerSource::Rhai,
    }
}

pub(crate) fn handle_catalog_action(app: &mut App, act: CatalogAction, default_src: FxMakerSource) -> bool {
    if let Some(path) = act.delete_user {
        match delete_user_fx_package(&path) {
            Ok(()) => {
                app.fx_ui.refresh_user_fx();
                app.toast(tr("Effect deleted from My Effects"));
            }
            Err(e) => app.toast(e),
        }
        return false;
    }
    if let Some(pkg) = act.picked {
        app.add_fx_package(pkg);
        return true;
    }
    if act.do_create {
        open_maker(app, default_src);
        return true;
    }
    if act.do_import {
        app.import_fx_from_disk();
        return true;
    }
    false
}

/// Floating FX Catalog window opened via `Act::AddFx` (F3 search or menus).
pub fn browser_window(app: &mut App, ctx: &egui::Context) {
    maker_window(app, ctx);
    if !app.fx_ui.browser_open {
        return;
    }
    app.fx_ui.ensure_user_fx();
    let mut open = true;
    let mut act = CatalogAction::default();
    let default_src = match app.fx_ui.browser_tab {
        CatalogTab::Category(c) => maker_source_for_category(c),
        CatalogTab::MyEffects => FxMakerSource::Material,
    };

    let win = egui::Window::new(tr("FX Catalog"))
        .open(&mut open)
        .default_size([380.0, 460.0])
        .min_size([310.0, 320.0]);
    crate::ui::shell::mobile_constrain_window(ctx, win).show(ctx, |ui| {
        let mut tab = app.fx_ui.browser_tab;
        act = catalog_picker_ui(ui, &mut tab, &mut app.fx_ui.search, &app.fx_ui.user_fx);
        app.fx_ui.browser_tab = tab;
    });

    if handle_catalog_action(app, act, default_src) {
        open = false;
    }
    app.fx_ui.browser_open = open;
}

pub(crate) fn catalog_picker_ui(
    ui: &mut egui::Ui,
    tab: &mut CatalogTab,
    search: &mut String,
    user_fx: &[UserFxEntry],
) -> CatalogAction {
    let t = tokens::of(ui);
    let row_h = tokens::row_height(ui);
    let tabs = [
        CatalogTab::Category(FxCategory::Surface),
        CatalogTab::Category(FxCategory::Geometry),
        CatalogTab::Category(FxCategory::PostFx),
        CatalogTab::Category(FxCategory::Generator),
        CatalogTab::MyEffects,
    ];
    let labels = [
        tr(FxCategory::Surface.name()),
        tr(FxCategory::Geometry.name()),
        tr(FxCategory::PostFx.name()),
        tr(FxCategory::Generator.name()),
        tr("My Effects"),
    ];
    let mut idx = tabs.iter().position(|c| *c == *tab).unwrap_or(0);
    if segmented_bar_full(ui, "fx_cat_tabs_v2", &labels, &mut idx, row_h) {
        *tab = tabs[idx];
    }
    ui.add_space(space::XS);
    let mut act = CatalogAction::default();
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(search)
                .hint_text(tr("Filter effects..."))
                .desired_width((ui.available_width() - 186.0).max(64.0)),
        );
        if secondary_button(ui, Some(Icon::Plus), tr("Create Effect"), Vec2::new(104.0, row_h))
            .on_hover_text(tr("Create a custom .atlas-fx effect"))
            .clicked()
        {
            act.do_create = true;
        }
        if secondary_button(ui, Some(Icon::FolderPlus), tr("Import"), Vec2::new(72.0, row_h))
            .on_hover_text(tr("Import .atlas-fx..."))
            .clicked()
        {
            act.do_import = true;
        }
    });
    ui.add_space(space::XS);

    let q = search.trim().to_lowercase();

    egui::ScrollArea::vertical().max_height(310.0).show(ui, |ui| {
        if *tab == CatalogTab::MyEffects && q.is_empty() && user_fx.is_empty() {
            ui.add_space(space::SM);
            ui.label(
                RichText::new(tr("No custom effects saved yet."))
                    .size(type_scale::BODY)
                    .color(t.ink_muted),
            );
            ui.add_space(space::XS);
            if primary_cta(
                ui,
                Some(Icon::Plus),
                tr("Create Effect"),
                Vec2::new(ui.available_width(), row_h),
            )
            .clicked()
            {
                act.do_create = true;
            }
            return;
        }

        if *tab == CatalogTab::MyEffects || !q.is_empty() {
            for entry in user_fx {
                let pkg = &entry.package;
                let text_match = q.is_empty()
                    || pkg.name.to_lowercase().contains(&q)
                    || pkg.description.to_lowercase().contains(&q)
                    || pkg.tags.iter().any(|tg| tg.to_lowercase().contains(&q));
                if !text_match {
                    continue;
                }
                let (clicked, deleted) = catalog_pkg_row(ui, &t, pkg, Some(&entry.path));
                if deleted {
                    act.delete_user = Some(entry.path.clone());
                } else if clicked {
                    act.picked = Some(pkg.clone());
                }
                ui.add_space(space::XS);
            }
        }

        if *tab != CatalogTab::MyEffects || !q.is_empty() {
            let catalog = builtin_catalog();
            for pkg in catalog {
                let cat_match = !q.is_empty() || *tab == CatalogTab::Category(pkg.category);
                let text_match = q.is_empty()
                    || pkg.name.to_lowercase().contains(&q)
                    || pkg.description.to_lowercase().contains(&q)
                    || pkg.tags.iter().any(|tg| tg.to_lowercase().contains(&q));
                if !cat_match || !text_match {
                    continue;
                }
                let (clicked, _) = catalog_pkg_row(ui, &t, pkg, None);
                if clicked {
                    act.picked = Some(pkg.clone());
                }
                ui.add_space(space::XS);
            }
        }
    });

    act
}

fn catalog_pkg_row(
    ui: &mut egui::Ui,
    t: &Tokens,
    pkg: &FxPackage,
    user_path: Option<&Path>,
) -> (bool, bool) {
    let mut clicked = false;
    let mut deleted = false;
    let row_w = ui.available_width();
    let del_w = if user_path.is_some() { 30.0 } else { 0.0 };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let card_w = (row_w - del_w - if user_path.is_some() { 4.0 } else { 0.0 }).max(120.0);
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(card_w, 44.0), Sense::click());
        let fill = if resp.hovered() { t.bg_hover } else { t.bg_elevated };
        let stroke = if resp.hovered() { t.accent } else { t.hairline };
        paint_machined_surface(
            ui.painter(),
            rect,
            CornerRadius::same(radius::CTRL),
            fill,
            stroke,
            false,
            t,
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
        let desc = if pkg.description.chars().count() > 42 {
            let truncated: String = pkg.description.chars().take(39).collect();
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
            clicked = true;
        }
        if user_path.is_some()
            && icon_button(ui, Some(Icon::Trash), "", false, Vec2::new(28.0, 44.0))
                .on_hover_text(tr("Delete"))
                .clicked()
        {
            deleted = true;
        }
    });
    (clicked, deleted)
}

fn is_surface_fx(fx: &FxInstance) -> bool {
    fx.package.category == FxCategory::Surface
        || matches!(fx.package.payload, FxPayload::MaterialGraph(_))
        || fx.has_material_bindings()
}

/// Object-scoped FX Rack rendered inside the Modifiers tab (Desktop + Mobile Deep Sheet).
pub fn object_fx_rack(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    object_fx_rack_filtered(app, ui, id, false);
}

/// Surface FX Rack rendered directly inside the Material tab (Desktop Material
/// tab and Mobile Deep Sheet Look tab) alongside standard Material controls.
pub fn object_surface_fx_rack(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    object_fx_rack_filtered(app, ui, id, true);
}

fn object_fx_rack_filtered(app: &mut App, ui: &mut egui::Ui, id: ObjId, surface_only: bool) {
    let Some(o) = app.scene.get(id) else { return };
    let indices: Vec<usize> = o
        .fx_rack
        .iter()
        .enumerate()
        .filter(|(_, fx)| !surface_only || is_surface_fx(fx))
        .map(|(i, _)| i)
        .collect();
    if !surface_only && indices.is_empty() {
        return;
    }
    let t = tokens::of(ui);
    let mut rack = o.fx_rack.clone();
    let mut remove_idx: Option<usize> = None;
    let mut promote_idx: Option<usize> = None;
    let mut open_nodes_req: Option<(usize, Domain)> = None;
    let mut export_pkg: Option<FxPackage> = None;
    let mut save_custom_inst: Option<FxInstance> = None;
    let mut run_gen_fx: Option<(FxInstance, bool)> = None;
    let mut surface_dirty = false;
    let mut changed = false;

    ui.add_space(space::XS);
    let mut open_maker_req = false;
    ui.horizontal(|ui| {
        let (ir, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
        icons::paint(ui.painter(), ir, Icon::Fx, t.accent);
        ui.label(
            RichText::new(if surface_only { tr("Surface FX") } else { tr("FX Rack") })
                .font(tokens::font_semibold(type_scale::META))
                .color(t.ink_secondary),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if surface_only {
                add_fx_popover_button(app, ui, "mat_tab_add_fx", FxCategory::Surface);
            }
            if icon_button(ui, Some(Icon::Plus), "", false, Vec2::splat(tokens::row_height(ui)))
                .on_hover_text(tr("Create Effect"))
                .clicked()
            {
                open_maker_req = true;
            }
        });
    });
    if open_maker_req {
        open_maker(
            app,
            if surface_only { FxMakerSource::Material } else { FxMakerSource::Modifiers },
        );
    }
    if indices.is_empty() {
        return;
    }
    ui.add_space(space::XS);

    for idx in indices {
        let Some(fx) = rack.get_mut(idx) else { continue };
        let salt_tag = if surface_only { "mat_fx" } else { "obj_fx" };
        let act = render_fx_card(ui, &t, (salt_tag, id, idx), fx, true);
        if act.changed {
            changed = true;
            if is_surface_fx(fx) {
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
        if act.save_custom {
            save_custom_inst = Some(fx.clone());
        }
        if act.run_generator {
            run_gen_fx = Some((fx.clone(), true));
        } else if act.committed && fx.enabled && fx.rhai_source().is_some() {
            run_gen_fx = Some((fx.clone(), false));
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
        let was_surface = rack.get(idx).is_some_and(is_surface_fx);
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
    if let Some(inst) = save_custom_inst {
        save_instance_as_custom_fx(app, &inst);
    }
    if let Some(pkg) = export_pkg {
        app.export_fx_to_disk(&pkg);
    }
    if let Some((fx, show_toast)) = run_gen_fx {
        app.run_generator_fx_on(id, &fx, show_toast);
    }
}

fn save_instance_as_custom_fx(app: &mut App, inst: &FxInstance) {
    let custom_name = if inst.package.builtin {
        format!("{} Custom", inst.package.name)
    } else {
        inst.package.name.clone()
    };
    let pkg = fx_package_from_instance(inst, &custom_name);
    match save_user_fx_package(&pkg) {
        Ok(_) => {
            app.fx_ui.refresh_user_fx();
            app.toast(format!("{}: {}", tr("Saved to My Effects"), pkg.name));
        }
        Err(e) => app.toast(e),
    }
}

/// Scene-wide Look / PostFX Rack rendered inside the Scene / Render Look section.
pub fn scene_fx_rack(app: &mut App, ui: &mut egui::Ui) {
    let t = tokens::of(ui);
    ui.add_space(space::XS);
    let mut open_maker_req = false;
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
            if icon_button(ui, Some(Icon::Plus), "", false, Vec2::splat(tokens::row_height(ui)))
                .on_hover_text(tr("Create Effect"))
                .clicked()
            {
                open_maker_req = true;
            }
        });
    });
    if open_maker_req {
        open_maker(app, FxMakerSource::Look);
    }

    if app.scene.fx_rack.is_empty() {
        return;
    }

    let mut rack = app.scene.fx_rack.clone();
    let mut remove_idx: Option<usize> = None;
    let mut export_pkg: Option<FxPackage> = None;
    let mut save_custom_inst: Option<FxInstance> = None;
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
        if act.save_custom {
            save_custom_inst = Some(fx.clone());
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
    if let Some(inst) = save_custom_inst {
        save_instance_as_custom_fx(app, &inst);
    }
    if let Some(pkg) = export_pkg {
        app.export_fx_to_disk(&pkg);
    }
}

#[derive(Default)]
struct CardAction {
    changed: bool,
    /// True when a knob finishes changing (drag released or discrete edit),
    /// used to auto-re-run `RhaiGenerator` FX in-place.
    committed: bool,
    remove: bool,
    promote_modifiers: bool,
    open_nodes: Option<Domain>,
    export: bool,
    save_custom: bool,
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
        // Card header: right-aligned action buttons first so truncated FX names never overflow narrow phones.
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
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
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let (ir, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                    let ic_col = if fx.enabled { t.accent } else { t.ink_muted };
                    icons::paint(ui.painter(), ir, category_icon(fx.package.category), ic_col);

                    let title_col = if fx.enabled { t.ink_primary } else { t.ink_muted };
                    ui.add(
                        egui::Label::new(
                            RichText::new(&fx.package.name)
                                .font(tokens::font_semibold(type_scale::BODY))
                                .color(title_col),
                        )
                        .truncate(),
                    );
                });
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
            let (ch, com) = render_knob_row(ui, t, (id_salt, &knob.id), fx, knob, fx.cracked_open);
            if ch {
                fx.sync_values_into_payload();
                act.changed = true;
            }
            if com {
                act.committed = true;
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
            ui.horizontal_wrapped(|ui| {
                if secondary_button(
                    ui,
                    Some(Icon::Plus),
                    tr("Save as Custom FX"),
                    Vec2::new(0.0, row_h),
                )
                .on_hover_text(tr("Save a tweaked variant into My Effects"))
                .clicked()
                {
                    act.save_custom = true;
                }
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
) -> (bool, bool) {
    let mut changed = false;
    let mut committed = false;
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
                    committed = true;
                }
                if resp.changed() {
                    fx.set_scalar(&knob.id, v);
                    changed = true;
                    if !resp.dragged() {
                        committed = true;
                    }
                }
                if resp.drag_stopped() {
                    committed = true;
                }
                if show_unlock_btn && knob.allow_unclamped {
                    let ic = if unlocked { Icon::Unlock } else { Icon::Lock };
                    if icon_button(ui, Some(ic), "", unlocked, Vec2::new(24.0, row_h))
                        .on_hover_text(tr("Unlock knob range"))
                        .clicked()
                    {
                        fx.toggle_unlock(&knob.id);
                        changed = true;
                        committed = true;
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
                        committed = true;
                    }
                });
            });
        }
        KnobKind::Toggle => {
            let mut on = fx.get_scalar(&knob.id) >= 0.5;
            if ui.checkbox(&mut on, &knob.label).changed() {
                fx.set_scalar(&knob.id, if on { 1.0 } else { 0.0 });
                changed = true;
                committed = true;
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
                                    committed = true;
                                }
                            }
                        });
                });
            }
        }
    }
    (changed, committed)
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
                    ModKind::Mirror { axis, merge } => {
                        ui.horizontal(|ui| {
                            for (ai, lbl) in ["X", "Y", "Z"].iter().enumerate() {
                                if ui.checkbox(&mut axis[ai], *lbl).changed() {
                                    act.changed = true;
                                }
                            }
                            if ui.checkbox(merge, tr("Merge")).changed() {
                                act.changed = true;
                            }
                        });
                    }
                    ModKind::Array { count, offset } => {
                        let mut cnt = *count as f32;
                        if elastic_scrub(ui, (id_salt, "arr_c", mi), tr("Count"), &mut cnt, 1.0, 32.0, 1.0, "", false).changed() {
                            *count = cnt.round().clamp(1.0, 32.0) as u32;
                            mod_edits.push((mi, "count", *count as f32));
                            act.changed = true;
                        }
                        if elastic_scrub(ui, (id_salt, "arr_x", mi), "Offset X", &mut offset.x, -10.0, 10.0, 0.05, " m", false).changed() {
                            mod_edits.push((mi, "offset_x", offset.x));
                            act.changed = true;
                        }
                        if elastic_scrub(ui, (id_salt, "arr_y", mi), "Offset Y", &mut offset.y, -10.0, 10.0, 0.05, " m", false).changed() {
                            mod_edits.push((mi, "offset_y", offset.y));
                            act.changed = true;
                        }
                        if elastic_scrub(ui, (id_salt, "arr_z", mi), "Offset Z", &mut offset.z, -10.0, 10.0, 0.05, " m", false).changed() {
                            mod_edits.push((mi, "offset_z", offset.z));
                            act.changed = true;
                        }
                    }
                    ModKind::Twist { angle_deg } => {
                        if elastic_scrub(ui, (id_salt, "tw_a", mi), tr("Angle"), angle_deg, -360.0, 360.0, 1.0, " deg", false).changed() {
                            mod_edits.push((mi, "angle", *angle_deg));
                            act.changed = true;
                        }
                    }
                    ModKind::Bend { axis, angle_deg } => {
                        ui.horizontal(|ui| {
                            for (ai, lbl) in ["X", "Y", "Z"].iter().enumerate() {
                                if ui.selectable_value(axis, ai, *lbl).changed() {
                                    act.changed = true;
                                }
                            }
                        });
                        if elastic_scrub(ui, (id_salt, "bnd_a", mi), tr("Angle"), angle_deg, -180.0, 180.0, 1.0, " deg", false).changed() {
                            mod_edits.push((mi, "angle", *angle_deg));
                            act.changed = true;
                        }
                    }
                    ModKind::Taper { axis, factor } => {
                        ui.horizontal(|ui| {
                            for (ai, lbl) in ["X", "Y", "Z"].iter().enumerate() {
                                if ui.selectable_value(axis, ai, *lbl).changed() {
                                    act.changed = true;
                                }
                            }
                        });
                        if elastic_scrub(ui, (id_salt, "tap_f", mi), tr("Factor"), factor, -2.0, 2.0, 0.02, "", false).changed() {
                            mod_edits.push((mi, "factor", *factor));
                            act.changed = true;
                        }
                    }
                    ModKind::Weld { distance } => {
                        if elastic_scrub(ui, (id_salt, "wld_d", mi), tr("Distance"), distance, 0.0, 0.5, 0.002, " m", false).changed() {
                            mod_edits.push((mi, "distance", *distance));
                            act.changed = true;
                        }
                    }
                    ModKind::Decimate { ratio } => {
                        if elastic_scrub(ui, (id_salt, "dec_r", mi), tr("Ratio"), ratio, 0.05, 1.0, 0.01, "", false).changed() {
                            mod_edits.push((mi, "ratio", *ratio));
                            act.changed = true;
                        }
                    }
                    ModKind::Cast { factor, radius, .. } => {
                        if elastic_scrub(ui, (id_salt, "cst_f", mi), tr("Factor"), factor, 0.0, 1.0, 0.01, "", false).changed() {
                            mod_edits.push((mi, "factor", *factor));
                            act.changed = true;
                        }
                        if elastic_scrub(ui, (id_salt, "cst_r", mi), tr("Radius"), radius, 0.0, 5.0, 0.05, " m", false).changed() {
                            mod_edits.push((mi, "radius", *radius));
                            act.changed = true;
                        }
                    }
                    ModKind::Screw { angle_deg, offset, steps, iterations } => {
                        if elastic_scrub(ui, (id_salt, "scr_a", mi), tr("Angle"), angle_deg, 15.0, 720.0, 2.0, " deg", false).changed() {
                            mod_edits.push((mi, "angle", *angle_deg));
                            act.changed = true;
                        }
                        if elastic_scrub(ui, (id_salt, "scr_o", mi), tr("Offset"), offset, -5.0, 5.0, 0.05, " m", false).changed() {
                            mod_edits.push((mi, "offset", *offset));
                            act.changed = true;
                        }
                        let mut st = *steps as f32;
                        if elastic_scrub(ui, (id_salt, "scr_s", mi), tr("Steps"), &mut st, 3.0, 64.0, 1.0, "", false).changed() {
                            *steps = st.round().clamp(3.0, 64.0) as u32;
                            mod_edits.push((mi, "steps", *steps as f32));
                            act.changed = true;
                        }
                        let mut it = *iterations as f32;
                        if elastic_scrub(ui, (id_salt, "scr_i", mi), tr("Iterations"), &mut it, 1.0, 8.0, 1.0, "", false).changed() {
                            *iterations = it.round().clamp(1.0, 8.0) as u32;
                            mod_edits.push((mi, "iterations", *iterations as f32));
                            act.changed = true;
                        }
                    }
                    ModKind::Skin { radius } => {
                        if elastic_scrub(ui, (id_salt, "skn_r", mi), tr("Radius"), radius, 0.01, 1.5, 0.01, " m", false).changed() {
                            mod_edits.push((mi, "radius", *radius));
                            act.changed = true;
                        }
                    }
                    ModKind::Lattice { strength, .. } => {
                        if elastic_scrub(ui, (id_salt, "lat_s", mi), tr("Strength"), strength, 0.0, 2.0, 0.02, "", false).changed() {
                            mod_edits.push((mi, "strength", *strength));
                            act.changed = true;
                        }
                    }
                    ModKind::Shrinkwrap { offset, .. } => {
                        if elastic_scrub(ui, (id_salt, "shw_o", mi), tr("Offset"), offset, -1.0, 1.0, 0.01, " m", false).changed() {
                            mod_edits.push((mi, "offset", *offset));
                            act.changed = true;
                        }
                    }
                    ModKind::Hook { radius, strength, .. } => {
                        if elastic_scrub(ui, (id_salt, "hk_s", mi), tr("Strength"), strength, 0.0, 2.0, 0.02, "", false).changed() {
                            mod_edits.push((mi, "strength", *strength));
                            act.changed = true;
                        }
                        if elastic_scrub(ui, (id_salt, "hk_r", mi), tr("Radius"), radius, 0.0, 5.0, 0.05, " m", false).changed() {
                            mod_edits.push((mi, "radius", *radius));
                            act.changed = true;
                        }
                    }
                    ModKind::Curve { axis, .. } => {
                        ui.horizontal(|ui| {
                            for (ai, lbl) in ["X", "Y", "Z"].iter().enumerate() {
                                if ui.selectable_value(axis, ai, *lbl).changed() {
                                    act.changed = true;
                                }
                            }
                        });
                    }
                    ModKind::Boolean { .. } | ModKind::Triangulate | ModKind::Nodes { .. } => {}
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

/// Sesh.fm-simple 3-step In-App Effect Maker window (clamped cleanly on Mobile).
pub fn maker_window(app: &mut App, ctx: &egui::Context) {
    if !app.fx_ui.maker.open {
        return;
    }
    let mut open = true;
    let mut switch_source: Option<FxMakerSource> = None;
    let mut do_apply = false;
    let mut do_save_lib = false;
    let mut do_export = false;
    let mut do_test_rhai = false;

    let win = egui::Window::new(tr("Create Effect"))
        .open(&mut open)
        .default_size([420.0, 560.0])
        .min_size([310.0, 360.0]);
    crate::ui::shell::mobile_constrain_window(ctx, win).show(ctx, |ui| {
        let t = tokens::of(ui);
        let row_h = tokens::row_height(ui);

        egui::ScrollArea::vertical().show(ui, |ui| {
            // Step 1: Pick Starting Point
            ui.label(
                RichText::new(tr("1. Starting Point"))
                    .font(tokens::font_semibold(type_scale::META))
                    .color(t.accent),
            );
            ui.add_space(space::XS);
            let sources = [
                (FxMakerSource::Material, tr("From Current Material")),
                (FxMakerSource::Modifiers, tr("From Current Modifiers")),
                (FxMakerSource::Look, tr("From Current Look")),
                (FxMakerSource::Rhai, tr("Blank Rhai Generator")),
            ];
            let cur_src = app.fx_ui.maker.source;
            ui.horizontal_wrapped(|ui| {
                for (src, lbl) in sources {
                    let selected = cur_src == src;
                    if crate::ui::primitives::pill_toggle_button(
                        ui,
                        None,
                        lbl,
                        selected,
                        Vec2::new(0.0, row_h),
                    )
                    .clicked()
                    {
                        switch_source = Some(src);
                    }
                }
            });

            hairline_sep(ui);

            // Step 2: Name, Category & Curated Knobs
            ui.label(
                RichText::new(tr("2. Name, Category & Knobs"))
                    .font(tokens::font_semibold(type_scale::META))
                    .color(t.accent),
            );
            ui.add_space(space::XS);

            let draft = &mut app.fx_ui.maker.draft;
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Name")).color(t.ink_secondary));
                let w = (ui.available_width() - 4.0).max(120.0);
                if ui.add(egui::TextEdit::singleline(&mut draft.package.name).desired_width(w)).changed() {
                    let slug = slugify_fx_id(&draft.package.name);
                    draft.package.id = format!(
                        "user.{}.{slug}",
                        draft.package.category.name().to_ascii_lowercase()
                    );
                }
            });
            ui.add_space(space::XS);
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Description")).color(t.ink_secondary));
                let w = (ui.available_width() - 4.0).max(120.0);
                ui.add(
                    egui::TextEdit::singleline(&mut draft.package.description)
                        .hint_text(tr("Short description..."))
                        .desired_width(w),
                );
            });
            ui.add_space(space::XS);
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Category")).color(t.ink_secondary));
                egui::ComboBox::from_id_salt("fx_maker_cat")
                    .selected_text(tr(draft.package.category.name()))
                    .show_ui(ui, |ui| {
                        for cat in FxCategory::BROWSER_TABS {
                            if ui.selectable_value(&mut draft.package.category, cat, tr(cat.name())).changed() {
                                let slug = slugify_fx_id(&draft.package.name);
                                draft.package.id = format!("user.{}.{slug}", cat.name().to_ascii_lowercase());
                            }
                        }
                    });
            });

            ui.add_space(space::SM);
            let targets = bindable_targets_for_payload(&draft.package.payload);

            // Live scrub test preview of featured knobs
            let featured_knobs: Vec<ExposedKnob> = draft.package.knobs.clone();
            if !featured_knobs.is_empty() {
                show_card(ui, &t, |ui| {
                    ui.label(
                        RichText::new(tr("Live Knob Preview"))
                            .font(tokens::font_semibold(type_scale::META))
                            .color(t.ink_secondary),
                    );
                    ui.add_space(space::XS);
                    for knob in &featured_knobs {
                        let (ch, _) = render_knob_row(ui, &t, ("maker_prev", &knob.id), draft, knob, true);
                        if ch {
                            draft.sync_values_into_payload();
                            let v = draft.get_value(&knob.id);
                            if let Some(k) = draft.package.knobs.iter_mut().find(|k| k.id == knob.id) {
                                k.default = v;
                            }
                        }
                    }
                });
                ui.add_space(space::XS);
            }

            // Knob editor rows
            let mut remove_knob: Option<usize> = None;
            let mut expanded = app.fx_ui.maker.expanded_knob;
            let knob_count = draft.package.knobs.len();
            for ki in 0..knob_count {
                let is_exp = expanded == Some(ki);
                let k_label = draft.package.knobs[ki].label.clone();
                let k_kind_tag = match draft.package.knobs[ki].kind {
                    KnobKind::Float => "Float",
                    KnobKind::Int => "Int",
                    KnobKind::ColorRgb => "Color",
                    KnobKind::Toggle => "Toggle",
                    KnobKind::Choice(_) => "Choice",
                };
                show_card(ui, &t, |ui| {
                    ui.horizontal(|ui| {
                        let toggle_lbl = if is_exp { "v" } else { ">" };
                        if ui.small_button(toggle_lbl).clicked() {
                            expanded = if is_exp { None } else { Some(ki) };
                        }
                        ui.label(
                            RichText::new(if k_label.is_empty() { tr("Knob") } else { &k_label })
                                .font(tokens::font_semibold(type_scale::BODY))
                                .color(t.ink_primary),
                        );
                        ui.label(
                            RichText::new(k_kind_tag)
                                .font(FontId::monospace(type_scale::META))
                                .color(t.ink_muted),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if icon_button(ui, Some(Icon::Trash), "", false, Vec2::splat(24.0))
                                .on_hover_text(tr("Remove"))
                                .clicked()
                            {
                                remove_knob = Some(ki);
                            }
                        });
                    });

                    if is_exp {
                        ui.add_space(space::XS);
                        let knob = &mut draft.package.knobs[ki];
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(tr("Label")).color(t.ink_secondary));
                            ui.text_edit_singleline(&mut knob.label);
                        });
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(tr("Type")).color(t.ink_secondary));
                            let mut kind_idx = match knob.kind {
                                KnobKind::Float => 0,
                                KnobKind::Int => 1,
                                KnobKind::ColorRgb => 2,
                                KnobKind::Toggle => 3,
                                KnobKind::Choice(_) => 0,
                            };
                            let kinds = [tr("Float"), tr("Int"), tr("Color"), tr("Toggle")];
                            if segmented_bar_full(ui, ("mk_ktype", ki), &kinds, &mut kind_idx, 24.0) {
                                knob.kind = match kind_idx {
                                    1 => KnobKind::Int,
                                    2 => KnobKind::ColorRgb,
                                    3 => KnobKind::Toggle,
                                    _ => KnobKind::Float,
                                };
                                if matches!(knob.kind, KnobKind::ColorRgb) {
                                    knob.default = [0.7, 0.7, 0.7, 1.0];
                                    knob.soft_min = 0.0;
                                    knob.soft_max = 1.0;
                                    knob.allow_unclamped = false;
                                } else if matches!(knob.kind, KnobKind::Toggle) {
                                    knob.default = [1.0, 0.0, 0.0, 1.0];
                                    knob.soft_min = 0.0;
                                    knob.soft_max = 1.0;
                                    knob.allow_unclamped = false;
                                }
                                draft.values.insert(knob.id.clone(), knob.default);
                            }
                        });
                        if matches!(knob.kind, KnobKind::Float | KnobKind::Int) {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(tr("Min")).color(t.ink_secondary));
                                let lo_ch = ui.add(egui::DragValue::new(&mut knob.soft_min).update_while_editing(false).speed(0.05)).changed();
                                ui.label(RichText::new(tr("Max")).color(t.ink_secondary));
                                let hi_ch = ui.add(egui::DragValue::new(&mut knob.soft_max).update_while_editing(false).speed(0.05)).changed();
                                ui.checkbox(&mut knob.allow_unclamped, tr("Unclamped"));
                                if lo_ch || hi_ch {
                                    if knob.soft_max <= knob.soft_min {
                                        knob.soft_max = knob.soft_min + 0.1;
                                    }
                                    for b in &mut knob.bindings {
                                        b.out_min = knob.soft_min;
                                        b.out_max = knob.soft_max;
                                    }
                                }
                            });
                        }
                        if !targets.is_empty() {
                            let cur_target = knob.bindings.first().map(|b| b.target.clone());
                            let cur_name = cur_target
                                .as_ref()
                                .and_then(|ct| targets.iter().find(|(_, tg, _, _)| tg == ct))
                                .map(|(lbl, _, _, _)| lbl.clone())
                                .unwrap_or_else(|| tr("None").to_string());
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(tr("Target")).color(t.ink_secondary));
                                egui::ComboBox::from_id_salt(("mk_bind", ki))
                                    .selected_text(cur_name)
                                    .show_ui(ui, |ui| {
                                        for (lbl, tg, lo, hi) in &targets {
                                            let selected = cur_target.as_ref() == Some(tg);
                                            if ui.selectable_label(selected, lbl).clicked() {
                                                knob.soft_min = *lo;
                                                knob.soft_max = *hi;
                                                knob.bindings = vec![KnobBinding::new(tg.clone(), *lo, *hi)];
                                            }
                                        }
                                    });
                            });
                        }
                    }
                });
                ui.add_space(space::XS);
            }
            app.fx_ui.maker.expanded_knob = expanded;

            if let Some(ki) = remove_knob {
                if ki < draft.package.knobs.len() {
                    let removed = draft.package.knobs.remove(ki);
                    draft.values.remove(&removed.id);
                    if app.fx_ui.maker.expanded_knob == Some(ki) {
                        app.fx_ui.maker.expanded_knob = None;
                    }
                }
            }

            if secondary_button(
                ui,
                Some(Icon::Plus),
                tr("Add Knob"),
                Vec2::new(ui.available_width(), row_h),
            )
            .clicked()
            {
                let next_i = draft.package.knobs.len();
                let (lbl, tg, lo, hi) = targets
                    .get(next_i % targets.len().max(1))
                    .cloned()
                    .unwrap_or_else(|| {
                        (
                            format!("Knob {}", next_i + 1),
                            BindingTarget::RhaiVar { name: format!("param_{}", next_i + 1) },
                            0.0,
                            1.0,
                        )
                    });
                let kid = format!("knob_{}", next_i + 1);
                let short_lbl = lbl.split(": ").last().unwrap_or(&lbl).to_string();
                let knob = ExposedKnob::float(
                    &kid,
                    &short_lbl,
                    (lo + hi) * 0.5,
                    lo,
                    hi,
                    vec![KnobBinding::new(tg, lo, hi)],
                );
                draft.values.insert(kid, knob.default);
                draft.package.knobs.push(knob);
                app.fx_ui.maker.expanded_knob = Some(draft.package.knobs.len() - 1);
            }

            // Optional Rhai source editor when authoring a Generator
            if let FxPayload::RhaiGenerator { source } = &mut draft.package.payload {
                ui.add_space(space::XS);
                disclosure(ui, "fx_maker_rhai_src", tr("Rhai Generator Script"), true, None, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(source)
                            .font(FontId::monospace(type_scale::META))
                            .desired_rows(6)
                            .desired_width(ui.available_width()),
                    );
                    if let Some(err) = &app.fx_ui.maker.rhai_error {
                        ui.label(RichText::new(err).color(t.danger).size(type_scale::META));
                    }
                    ui.add_space(space::XS);
                    if secondary_button(
                        ui,
                        Some(Icon::Play),
                        tr("Test Script"),
                        Vec2::new(ui.available_width(), row_h),
                    )
                    .clicked()
                    {
                        do_test_rhai = true;
                    }
                });
            }

            hairline_sep(ui);

            // Step 3: Save & Apply
            ui.label(
                RichText::new(tr("3. Save & Apply"))
                    .font(tokens::font_semibold(type_scale::META))
                    .color(t.accent),
            );
            ui.add_space(space::XS);
            if primary_cta(
                ui,
                Some(Icon::Fx),
                tr("Apply to Scene"),
                Vec2::new(ui.available_width(), row_h),
            )
            .clicked()
            {
                do_apply = true;
            }
            ui.add_space(space::XS);
            ui.horizontal_wrapped(|ui| {
                if secondary_button(
                    ui,
                    Some(Icon::Save),
                    tr("Save to My Effects"),
                    Vec2::new(0.0, row_h),
                )
                .clicked()
                {
                    do_save_lib = true;
                }
                if secondary_button(
                    ui,
                    Some(Icon::FolderPlus),
                    tr("Export .atlas-fx..."),
                    Vec2::new(0.0, row_h),
                )
                .clicked()
                {
                    do_export = true;
                }
            });
        });
    });

    if let Some(src) = switch_source {
        open_maker(app, src);
        return;
    }
    if do_test_rhai {
        let vars = app.fx_ui.maker.draft.rhai_vars();
        if let Some(src) = app.fx_ui.maker.draft.rhai_source() {
            let opts = atlas_core::script::Options { project_dir: None, files_anywhere: false };
            let res = atlas_core::script::run_with_vars(
                src,
                &vars,
                &atlas_core::scene::Scene::default(),
                &[],
                app.frame,
                &opts,
            );
            if let Some(err) = res.error {
                app.fx_ui.maker.rhai_error = Some(err);
            } else {
                app.fx_ui.maker.rhai_error = None;
                app.toast(tr("Script OK"));
            }
        }
    }
    if do_apply {
        let pkg = fx_package_from_instance(&app.fx_ui.maker.draft, &app.fx_ui.maker.draft.package.name);
        app.add_fx_package(pkg);
    }
    if do_save_lib {
        let pkg = fx_package_from_instance(&app.fx_ui.maker.draft, &app.fx_ui.maker.draft.package.name);
        match save_user_fx_package(&pkg) {
            Ok(_) => {
                app.fx_ui.refresh_user_fx();
                app.toast(format!("{}: {}", tr("Saved to My Effects"), pkg.name));
            }
            Err(e) => app.toast(e),
        }
    }
    if do_export {
        let pkg = fx_package_from_instance(&app.fx_ui.maker.draft, &app.fx_ui.maker.draft.package.name);
        app.export_fx_to_disk(&pkg);
    }
    app.fx_ui.maker.open = open;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_fx_library_save_list_delete_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "atlas3d-fx-lib-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);

        let pkg_mat = package_from_material("Brushed Custom", &atlas_core::scene::Material::default(), None);
        let pkg_rhai = package_blank_rhai("Ring Gen");

        let p1 = save_user_fx_package_in(&dir, &pkg_mat).expect("save material fx");
        let p2 = save_user_fx_package_in(&dir, &pkg_rhai).expect("save rhai fx");
        assert!(p1.exists() && p2.exists());
        assert_eq!(p1.extension().and_then(|e| e.to_str()), Some("atlas-fx"));

        let listed = list_user_fx_packages_in(&dir);
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].package.name, "Brushed Custom");
        assert_eq!(listed[1].package.name, "Ring Gen");
        assert!(!listed[0].package.builtin);

        delete_user_fx_package_at(&p1).expect("delete first fx");
        let after = list_user_fx_packages_in(&dir);
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].package.name, "Ring Gen");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
