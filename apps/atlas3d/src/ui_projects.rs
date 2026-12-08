//! UI for Projects (Sesh.fm-style Home launcher), Previous Versions,
//! Object Library ("My Models"), ZIP Backup Export/Import, and Direct Downloads.

use crate::actions::Act;
use crate::app::App;
use crate::tr;
use crate::ui::icons::{self, Icon};
use crate::ui::primitives::{
    hairline_sep, icon_button, icon_button_r, menu_row, paint_top_edge_line, popup_frame,
    primary_cta, secondary_button, segmented_bar_full, show_card,
};
use crate::ui::shell;
use crate::ui::tokens::{self, radius, space, type_scale};
use atlas_core::projects::{self, clean_project_name, ProjectInfo};
use eframe::egui::{self, Color32, CornerRadius, Margin, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use std::path::{Path, PathBuf};

#[derive(Clone, PartialEq, Eq, Debug)]
enum HomeTouchMenu {
    More,
    Language,
    Card(String),
}

/// Cached project list for the Home launcher so `std::fs::read_dir` is never
/// called per frame. Invalidated on opening Home, creating/saving/renaming/
/// duplicating/deleting/importing a project, or tapping Refresh.
#[derive(Default)]
pub struct ProjectsCache {
    entries: Vec<ProjectInfo>,
    loaded: bool,
    was_home_open: bool,
    scan_count: usize,
    touch_menu: Option<HomeTouchMenu>,
}

impl ProjectsCache {
    pub fn invalidate(&mut self) {
        self.loaded = false;
    }

    pub fn sync_home_open(&mut self, open: bool) {
        if open && !self.was_home_open {
            self.invalidate();
            self.touch_menu = None;
        }
        self.was_home_open = open;
    }

    pub fn list(&mut self, root: &Path) -> &[ProjectInfo] {
        if !self.loaded {
            self.entries = projects::list_projects(root);
            self.loaded = true;
            self.scan_count = self.scan_count.saturating_add(1);
        }
        &self.entries
    }

    #[cfg(test)]
    pub fn scan_count(&self) -> usize {
        self.scan_count
    }
}

/// Draws all project, versions, library, and download dialogs.
pub fn show(app: &mut App, ctx: &egui::Context) {
    let home_showing = (app.ui_state.welcome || app.ui_state.home_open)
        && app.ui_state.new_project_dialog.is_none()
        && app.ui_state.rename_project_dialog.is_none()
        && app.ui_state.delete_project_dialog.is_none()
        && !app.ui_state.library_open
        && !app.ui_state.downloads_open
        && !app.ui_state.prefs_open
        && !app.ui_state.about_open;
    app.projects_cache.sync_home_open(home_showing);
    if home_showing {
        home_screen(app, ctx);
    } else if app.pending_recovery.is_some() {
        floating_recovery_banner(app, ctx);
    }

    crate::ui_batch_backup::show(app, ctx);

    if app.ui_state.versions_open {
        versions_dialog(app, ctx);
    }

    if app.ui_state.library_open {
        library_dialog(app, ctx);
    }

    if app.ui_state.downloads_open {
        downloads_dialog(app, ctx);
    }

    // Modal subdialogs
    if let Some(suggested) = app.ui_state.new_project_dialog.clone() {
        new_project_modal(app, ctx, suggested);
    }

    if let Some((old_name, current_input)) = app.ui_state.rename_project_dialog.clone() {
        rename_project_modal(app, ctx, old_name, current_input);
    }

    if let Some(name) = app.ui_state.delete_project_dialog.clone() {
        delete_project_modal(app, ctx, name);
    }

    if let Some((scene_idx, current_input)) = app.ui_state.rename_scene_dialog.clone() {
        rename_scene_modal(app, ctx, scene_idx, current_input);
    }

    if let Some((path, label)) = app.ui_state.restore_version_confirm.clone() {
        restore_version_modal(app, ctx, path, label);
    }

    if let Some((obj_id, name)) = app.ui_state.save_to_library_dialog.clone() {
        save_to_library_modal(app, ctx, obj_id, name);
    }

    if let Some((path, name)) = app.ui_state.delete_library_dialog.clone() {
        delete_library_modal(app, ctx, path, name);
    }
    if let Some((path, desc)) = app.thumbnail_request.take() {
        let renderer = app.renderer.clone();
        let cb = egui_glow::CallbackFn::new(move |_info, painter| {
            let gl = painter.gl();
            let mut renderer = renderer.lock().unwrap();
            if renderer.is_none() {
                *renderer = crate::render::Renderer::new(gl).ok();
            }
            if let Some(renderer) = renderer.as_mut() {
                if let Ok(px) = renderer.render_image(gl, &desc, 384, 216, 1) {
                    let _ =
                        image::save_buffer(&path, &px, 384, 216, image::ExtendedColorType::Rgba8);
                }
            }
        });
        ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::unique("project_thumbnail_capture"),
        ))
        .add(egui::PaintCallback {
            rect: ctx.content_rect(),
            callback: std::sync::Arc::new(cb),
        });
    }
}

// ---------------------------------------------------------------------------
// Home Launcher (Clean Sesh.fm-style Hub, Desktop + Mobile Native)
// ---------------------------------------------------------------------------

fn create_and_open_new_project(app: &mut App, root: &Path) {
    let name = projects::unique_project_name(root, tr("Project"));
    app.open_project(&name);
    app.projects_cache.invalidate();
    app.ui_state.welcome = false;
    app.ui_state.home_open = false;
    app.prefs.first_run_done = true;
}

fn home_screen(app: &mut App, ctx: &egui::Context) {
    let mut close = false;
    let root = crate::platform::projects_dir();
    let mut projects = app.projects_cache.list(&root).to_vec();

    let filter = app.ui_state.home_filter.trim().to_lowercase();
    if !filter.is_empty() {
        projects.retain(|p| p.name.to_lowercase().contains(&filter));
    }

    match app.ui_state.home_order {
        1 => projects.sort_by_cached_key(|a| a.name.to_lowercase()),
        _ => projects.sort_by_key(|a| std::cmp::Reverse(a.modified)),
    }

    let t = tokens::ctx(ctx);
    let safe = shell::safe_rect(ctx);
    let touch = shell::is_touch_ui(ctx);
    let narrow = safe.width() < 560.0;
    // A phone on its side is wide but short: thin margins so the projects fit.
    let short = safe.height() < 480.0;
    let margin = if narrow || short { 8.0 } else { 24.0 };
    let pad = if narrow { 10i8 } else { 16i8 };
    let modal_w = (safe.width() - margin * 2.0).clamp(260.0, 960.0);
    let modal_h = (safe.height() - margin * 2.0).clamp(240.0, 720.0);
    let inner_w = (modal_w - f32::from(pad) * 2.0).max(220.0);
    let inner_h = (modal_h - f32::from(pad) * 2.0).max(200.0);
    let row_h = if touch { space::ROW_TOUCH } else { 32.0 };
    let x = safe.center().x - modal_w * 0.5;
    let y = safe.center().y - modal_h * 0.5;

    let modal = egui::Modal::new(egui::Id::unique("home_screen"))
        .area(
            egui::Area::new(egui::Id::unique("home_screen_area"))
                .fixed_pos(Pos2::new(x, y))
                .constrain_to(safe.shrink(4.0))
                .order(egui::Order::Middle),
        )
        .frame(popup_frame(&t, radius::CAPSULE, Margin::same(pad)))
        .backdrop_color(Color32::from_black_alpha(if t.dark { 148 } else { 96 }))
        .show(ctx, |ui| {
            ui.set_min_size(Vec2::new(inner_w, inner_h));
            ui.set_max_size(Vec2::new(inner_w, inner_h));
            ui.spacing_mut().item_spacing.y = space::SM;

            // Top bar: Wordmark + 3 top-level actions (New Project, Import, More) + Close.
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = space::XS;
                ui.label(
                    RichText::new("ATLAS 3D")
                        .font(tokens::font_semibold(if narrow { 18.0 } else { 22.0 }))
                        .color(t.accent),
                );
                ui.label(
                    RichText::new(format!("v{}", crate::app::VERSION))
                        .font(egui::FontId::monospace(type_scale::META))
                        .color(t.ink_muted),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = space::XS;
                    if icon_button(ui, Some(Icon::Close), "", false, Vec2::splat(row_h))
                        .on_hover_text(tr("Close"))
                        .clicked()
                    {
                        close = true;
                    }
                    let more_btn = icon_button(
                        ui,
                        Some(Icon::More),
                        "",
                        matches!(
                            app.projects_cache.touch_menu,
                            Some(HomeTouchMenu::More | HomeTouchMenu::Language)
                        ),
                        Vec2::splat(row_h),
                    )
                    .on_hover_text(tr("More"));
                    if touch {
                        if more_btn.clicked() {
                            app.projects_cache.touch_menu = Some(HomeTouchMenu::More);
                        }
                    } else {
                        egui::Popup::menu(&more_btn).show(|ui| {
                            ui.set_min_width(210.0);
                            home_more_menu_desktop(ui, app, ctx, &mut close);
                        });
                    }
                    if !narrow {
                        if secondary_button(
                            ui,
                            Some(Icon::FolderPlus),
                            tr("Import"),
                            Vec2::new(0.0, row_h),
                        )
                        .clicked()
                        {
                            Act::Import.run(app, ctx);
                            close = true;
                        }
                        if primary_cta(
                            ui,
                            Some(Icon::Plus),
                            tr("New Project"),
                            Vec2::new(0.0, row_h),
                        )
                        .clicked()
                        {
                            create_and_open_new_project(app, &root);
                            close = true;
                        }
                    }
                });
            });

            if narrow {
                // Mobile / narrow phones: full-width 2-button primary CTA strip (no clipped borders).
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = space::XS;
                    let half = ((ui.available_width() - space::XS) * 0.5).max(100.0);
                    if primary_cta(
                        ui,
                        Some(Icon::Plus),
                        tr("New Project"),
                        Vec2::new(half, row_h),
                    )
                    .clicked()
                    {
                        create_and_open_new_project(app, &root);
                        close = true;
                    }
                    if secondary_button(
                        ui,
                        Some(Icon::FolderPlus),
                        tr("Import"),
                        Vec2::new(half, row_h),
                    )
                    .clicked()
                    {
                        Act::Import.run(app, ctx);
                        close = true;
                    }
                });
            }

            if app.pending_recovery.is_some() {
                recovery_banner_card(app, ui, &mut close);
            }

            hairline_sep(ui);

            // Search + sort segmented control + refresh row.
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = space::XS;
                let (ic_r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                icons::paint(ui.painter(), ic_r, Icon::Search, t.ink_muted);

                // Wide enough for the longest labels (Spanish «Recientes»).
                let sort_w = if narrow { 150.0 } else { 170.0 };
                let search_w = (ui.available_width() - sort_w - row_h - space::XS * 3.0).max(80.0);
                ui.add_sized(
                    Vec2::new(search_w, row_h),
                    egui::TextEdit::singleline(&mut app.ui_state.home_filter)
                        .hint_text(tr("Search projects...")),
                );

                let mut ord_idx = usize::from(app.ui_state.home_order == 1);
                let labels = [tr("Recent"), tr("Name")];
                ui.allocate_ui_with_layout(
                    Vec2::new(sort_w, row_h),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        if segmented_bar_full(ui, "home_sort_seg", &labels, &mut ord_idx, row_h) {
                            app.ui_state.home_order = ord_idx;
                        }
                    },
                );

                if icon_button(ui, Some(Icon::Reset), "", false, Vec2::splat(row_h))
                    .on_hover_text(tr("Refresh"))
                    .clicked()
                {
                    app.projects_cache.invalidate();
                    app.project_thumbnails.clear();
                }
            });

            // Responsive Projects Grid.
            let scroll_h = ui.available_height().max(96.0);
            egui::ScrollArea::vertical()
                .id_salt("home_projects_scroll")
                .max_height(scroll_h)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if projects.is_empty() {
                        ui.add_space(28.0);
                        ui.vertical_centered(|ui| {
                            if app.ui_state.home_filter.trim().is_empty() {
                                ui.label(
                                    RichText::new(tr("No projects yet. Create a new one to start."))
                                        .color(t.ink_muted)
                                        .size(type_scale::TITLE),
                                );
                                ui.add_space(space::SM);
                                if primary_cta(
                                    ui,
                                    Some(Icon::Plus),
                                    tr("New Project"),
                                    Vec2::new(180.0, row_h),
                                )
                                .clicked()
                                {
                                    create_and_open_new_project(app, &root);
                                    close = true;
                                }
                            } else {
                                ui.label(
                                    RichText::new(tr("No projects match the search."))
                                        .color(t.ink_muted)
                                        .size(type_scale::BODY),
                                );
                            }
                        });
                    } else {
                        let avail = ui.available_width().max(200.0);
                        let cols = if touch || narrow {
                            if avail < 310.0 { 1 } else { 2 }
                        } else if avail >= 860.0 {
                            4
                        } else if avail >= 580.0 {
                            3
                        } else {
                            2
                        };
                        let gap = space::SM;
                        let card_w =
                            ((avail - gap * (cols as f32 - 1.0)) / cols as f32).floor().max(120.0);

                        for chunk in projects.chunks(cols) {
                            // Cards of a row aligned at the top.
                            ui.with_layout(egui::Layout::left_to_right(egui::Align::Min), |ui| {
                                ui.spacing_mut().item_spacing.x = gap;
                                for proj in chunk {
                                    render_project_card(
                                        ui, app, proj, card_w, touch, &mut close,
                                    );
                                }
                            });
                            ui.add_space(gap);
                        }
                    }

                    // External recent `.atlas` files (outside managed projects dir).
                    let external_recent: Vec<String> = app
                        .prefs
                        .recent
                        .iter()
                        .filter(|p| !Path::new(p).starts_with(&root))
                        .cloned()
                        .collect();
                    if !external_recent.is_empty() {
                        ui.add_space(space::SM);
                        hairline_sep(ui);
                        ui.add_space(space::XS);
                        ui.label(
                            RichText::new(tr("Recent"))
                                .font(tokens::font_semibold(type_scale::META))
                                .color(t.ink_muted),
                        );
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::splat(space::XS);
                            for recent in external_recent {
                                let label = Path::new(&recent)
                                    .file_name()
                                    .unwrap_or_default()
                                    .to_string_lossy()
                                    .into_owned();
                                if secondary_button(
                                    ui,
                                    Some(Icon::Folder),
                                    &label,
                                    Vec2::new(0.0, row_h),
                                )
                                .clicked()
                                {
                                    if app.is_dirty() {
                                        app.ui_state.confirm =
                                            Some(crate::app::Confirm::OpenPath(recent.into()));
                                    } else {
                                        app.load_path(recent.into());
                                    }
                                    close = true;
                                }
                            }
                        });
                    }
                });
        });

    let r = modal.response.rect;
    paint_top_edge_line(
        &ctx.layer_painter(modal.response.layer_id),
        r,
        radius::CAPSULE,
        radius::CAPSULE,
        1.5,
        t.shine_top,
    );

    if app.projects_cache.touch_menu.is_some() {
        home_touch_sheet(app, ctx, &mut close);
    }

    if close || (!touch && ctx.input(|i| i.key_pressed(egui::Key::Escape))) {
        app.ui_state.welcome = false;
        app.ui_state.home_open = false;
        app.prefs.first_run_done = true;
        app.projects_cache.touch_menu = None;
    }
}

fn home_more_menu_desktop(
    ui: &mut egui::Ui,
    app: &mut App,
    ctx: &egui::Context,
    close: &mut bool,
) {
    if menu_row(ui, Some(Icon::Folder), tr("Open"), "", false, true).clicked() {
        Act::Open.run(app, ctx);
        *close = true;
        ui.close();
    }
    if menu_row(ui, Some(Icon::FolderPlus), tr("Model Library"), "", false, true).clicked() {
        Act::Library.run(app, ctx);
        ui.close();
    }
    if menu_row(ui, Some(Icon::ArrowRight), tr("Direct Downloads"), "", false, true).clicked() {
        Act::Downloads.run(app, ctx);
        ui.close();
    }
    hairline_sep(ui);
    if menu_row(ui, Some(Icon::Save), tr("Batch Backup"), "", false, true).clicked() {
        Act::BatchBackup.run(app, ctx);
        ui.close();
    }
    if menu_row(ui, Some(Icon::FolderPlus), tr("Import Project Backup..."), "", false, true)
        .clicked()
    {
        Act::ImportBackup.run(app, ctx);
        *close = true;
        ui.close();
    }
    if menu_row(ui, Some(Icon::Mesh), tr("Import Unity Project..."), "", false, true).clicked() {
        Act::ImportUnity.run(app, ctx);
        ui.close();
    }
    hairline_sep(ui);
    ui.menu_button(tr("Language"), |ui| {
        for l in atlas_core::i18n::Lang::ALL {
            if menu_row(ui, None, l.native_name(), "", app.prefs.lang == l, true).clicked() {
                app.prefs.lang = l;
                atlas_core::i18n::set_lang(l);
                app.prefs_dirty = true;
                ui.close();
            }
        }
    });
    if menu_row(ui, Some(Icon::Settings), tr("Preferences"), "", false, true).clicked() {
        Act::Preferences.run(app, ctx);
        ui.close();
    }
    if menu_row(ui, Some(Icon::Sliders), tr("About"), "", false, true).clicked() {
        Act::About.run(app, ctx);
        ui.close();
    }
    if let Some(path) = App::autosave_path() {
        hairline_sep(ui);
        if menu_row(ui, Some(Icon::Undo), tr("Recover Last Session"), "", false, true).clicked() {
            if app.is_dirty() {
                app.ui_state.confirm = Some(crate::app::Confirm::OpenPath(path));
            } else {
                app.load_path(path);
                app.file = None;
            }
            *close = true;
            ui.close();
        }
    }
}

fn home_touch_sheet(app: &mut App, ctx: &egui::Context, close_home: &mut bool) {
    let Some(menu) = app.projects_cache.touch_menu.clone() else {
        return;
    };
    let t = tokens::ctx(ctx);
    let sr = shell::safe_rect(ctx);
    let sheet_w = (sr.width() - 24.0).clamp(220.0, 380.0);
    let max_h = (sr.height() * 0.72).clamp(200.0, 520.0);
    let x = sr.center().x - sheet_w * 0.5;
    let y = (sr.top() + (sr.height() - max_h) * 0.35).max(sr.top() + 8.0);
    let mut dismiss = false;
    let mut next_menu: Option<HomeTouchMenu> = None;

    let title = match &menu {
        HomeTouchMenu::More => tr("More").to_string(),
        HomeTouchMenu::Language => tr("Language").to_string(),
        HomeTouchMenu::Card(name) => name.clone(),
    };

    let modal = egui::Modal::new(egui::Id::unique("home_touch_sheet_modal"))
        .area(
            egui::Area::new(egui::Id::unique("home_touch_sheet_area"))
                .fixed_pos(Pos2::new(x, y))
                .constrain_to(sr.shrink(4.0))
                .order(egui::Order::Foreground),
        )
        .frame(popup_frame(&t, radius::CAPSULE, Margin::same(10)))
        .backdrop_color(Color32::from_black_alpha(if t.dark { 118 } else { 76 }))
        .show(ctx, |ui| {
            ui.set_width((sheet_w - 20.0).max(180.0));
            ui.set_max_height(max_h);
            ui.spacing_mut().interact_size.y = space::ROW_TOUCH;
            ui.spacing_mut().item_spacing.y = space::XS;

            ui.horizontal(|ui| {
                if matches!(menu, HomeTouchMenu::Language)
                    && icon_button_r(
                        ui,
                        Some(Icon::ChevronLeft),
                        tr("Back"),
                        false,
                        Vec2::new(72.0, space::ROW_TOUCH),
                        radius::CAPSULE_IN,
                    )
                    .clicked()
                {
                    next_menu = Some(HomeTouchMenu::More);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if icon_button_r(
                        ui,
                        Some(Icon::Close),
                        "",
                        false,
                        Vec2::splat(space::ROW_TOUCH),
                        radius::CAPSULE_IN,
                    )
                    .clicked()
                    {
                        dismiss = true;
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&title)
                                    .font(tokens::font_semibold(type_scale::TITLE))
                                    .color(t.ink_primary),
                            )
                            .truncate(),
                        );
                    });
                });
            });

            hairline_sep(ui);

            egui::ScrollArea::vertical()
                .max_height((max_h - space::ROW_TOUCH - 36.0).max(120.0))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().interact_size.y = space::ROW_TOUCH;
                    ui.spacing_mut().item_spacing.y = space::XS;
                    match &menu {
                        HomeTouchMenu::More => {
                            if menu_row(ui, Some(Icon::Folder), tr("Open"), "", false, true)
                                .clicked()
                            {
                                Act::Open.run(app, ctx);
                                *close_home = true;
                                dismiss = true;
                            }
                            if menu_row(
                                ui,
                                Some(Icon::FolderPlus),
                                tr("Model Library"),
                                "",
                                false,
                                true,
                            )
                            .clicked()
                            {
                                Act::Library.run(app, ctx);
                                dismiss = true;
                            }
                            if menu_row(
                                ui,
                                Some(Icon::ArrowRight),
                                tr("Direct Downloads"),
                                "",
                                false,
                                true,
                            )
                            .clicked()
                            {
                                Act::Downloads.run(app, ctx);
                                dismiss = true;
                            }
                            hairline_sep(ui);
                            if menu_row(ui, Some(Icon::Save), tr("Batch Backup"), "", false, true)
                                .clicked()
                            {
                                Act::BatchBackup.run(app, ctx);
                                dismiss = true;
                            }
                            if menu_row(
                                ui,
                                Some(Icon::FolderPlus),
                                tr("Import Project Backup..."),
                                "",
                                false,
                                true,
                            )
                            .clicked()
                            {
                                Act::ImportBackup.run(app, ctx);
                                *close_home = true;
                                dismiss = true;
                            }
                            if menu_row(
                                ui,
                                Some(Icon::Mesh),
                                tr("Import Unity Project..."),
                                "",
                                false,
                                true,
                            )
                            .clicked()
                            {
                                Act::ImportUnity.run(app, ctx);
                                dismiss = true;
                            }
                            hairline_sep(ui);
                            if menu_row(ui, Some(Icon::World), tr("Language"), "", false, true)
                                .clicked()
                            {
                                next_menu = Some(HomeTouchMenu::Language);
                            }
                            if menu_row(
                                ui,
                                Some(Icon::Settings),
                                tr("Preferences"),
                                "",
                                false,
                                true,
                            )
                            .clicked()
                            {
                                Act::Preferences.run(app, ctx);
                                dismiss = true;
                            }
                            if menu_row(ui, Some(Icon::Sliders), tr("About"), "", false, true)
                                .clicked()
                            {
                                Act::About.run(app, ctx);
                                dismiss = true;
                            }
                            if let Some(path) = App::autosave_path() {
                                hairline_sep(ui);
                                if menu_row(
                                    ui,
                                    Some(Icon::Undo),
                                    tr("Recover Last Session"),
                                    "",
                                    false,
                                    true,
                                )
                                .clicked()
                                {
                                    if app.is_dirty() {
                                        app.ui_state.confirm =
                                            Some(crate::app::Confirm::OpenPath(path));
                                    } else {
                                        app.load_path(path);
                                        app.file = None;
                                    }
                                    *close_home = true;
                                    dismiss = true;
                                }
                            }
                        }
                        HomeTouchMenu::Language => {
                            for l in atlas_core::i18n::Lang::ALL {
                                if menu_row(
                                    ui,
                                    None,
                                    l.native_name(),
                                    "",
                                    app.prefs.lang == l,
                                    true,
                                )
                                .clicked()
                                {
                                    app.prefs.lang = l;
                                    atlas_core::i18n::set_lang(l);
                                    app.prefs_dirty = true;
                                    dismiss = true;
                                }
                            }
                        }
                        HomeTouchMenu::Card(name) => {
                            if menu_row(ui, Some(Icon::Folder), tr("Open"), "", false, true)
                                .clicked()
                            {
                                app.open_project(name);
                                *close_home = true;
                                dismiss = true;
                            }
                            if menu_row(ui, Some(Icon::Edit), tr("Rename"), "", false, true)
                                .clicked()
                            {
                                app.ui_state.rename_project_dialog =
                                    Some((name.clone(), name.clone()));
                                dismiss = true;
                            }
                            if menu_row(
                                ui,
                                Some(Icon::Duplicate),
                                tr("Duplicate"),
                                "",
                                false,
                                true,
                            )
                            .clicked()
                            {
                                duplicate_project_action(app, name);
                                dismiss = true;
                            }
                            if menu_row(
                                ui,
                                Some(Icon::Save),
                                tr("Export Project Backup..."),
                                "",
                                false,
                                true,
                            )
                            .clicked()
                            {
                                app.open_project(name);
                                Act::ExportBackup.run(app, ctx);
                                *close_home = true;
                                dismiss = true;
                            }
                            hairline_sep(ui);
                            if menu_row(ui, Some(Icon::Trash), tr("Delete"), "", false, true)
                                .clicked()
                            {
                                app.ui_state.delete_project_dialog = Some(name.clone());
                                dismiss = true;
                            }
                        }
                    }
                });
        });

    if let Some(m) = next_menu {
        app.projects_cache.touch_menu = Some(m);
    } else if dismiss || modal.should_close() {
        app.projects_cache.touch_menu = None;
    }
}

fn duplicate_project_action(app: &mut App, name: &str) {
    let root = crate::platform::projects_dir();
    match projects::duplicate_project(&root, name) {
        Ok(copy) => {
            app.projects_cache.invalidate();
            app.toast(format!("{}: {copy}", tr("Project duplicated")));
        }
        Err(e) => app.toast(format!("{}: {e}", tr("Could not duplicate"))),
    }
}

fn paint_neutral_project_placeholder(
    painter: &egui::Painter,
    rect: Rect,
    proj_name: &str,
    t: &tokens::Tokens,
) {
    let cr = CornerRadius::same(radius::CTRL);
    painter.rect_filled(rect, cr, t.bg_well);
    painter.rect_stroke(rect, cr, Stroke::new(1.0, t.hairline), egui::StrokeKind::Inside);

    // Subtle machined wireframe cube emblem in neutral ink.
    let cx = rect.center().x;
    let cy = rect.center().y - 6.0;
    let s = (rect.height() * 0.22).clamp(12.0, 22.0);
    let dx = s * 0.86;
    let dy = s * 0.48;
    let stroke = Stroke::new(1.2, t.ink_muted.gamma_multiply(0.32));
    let top = Pos2::new(cx, cy - s);
    let tr_p = Pos2::new(cx + dx, cy - dy);
    let br_p = Pos2::new(cx + dx, cy + dy);
    let bot = Pos2::new(cx, cy + s);
    let bl_p = Pos2::new(cx - dx, cy + dy);
    let tl_p = Pos2::new(cx - dx, cy - dy);
    let mid = Pos2::new(cx, cy);
    for [a, b] in [
        [top, tr_p],
        [tr_p, br_p],
        [br_p, bot],
        [bot, bl_p],
        [bl_p, tl_p],
        [tl_p, top],
        [tl_p, mid],
        [tr_p, mid],
        [mid, bot],
    ] {
        painter.line_segment([a, b], stroke);
    }

    let initials: String = proj_name
        .split_whitespace()
        .filter_map(|w| w.chars().find(|c| c.is_ascii_alphanumeric()))
        .take(2)
        .collect::<String>()
        .to_uppercase();
    let monogram = if initials.is_empty() { "3D".to_string() } else { initials };
    painter.text(
        Pos2::new(rect.left() + 8.0, rect.bottom() - 10.0),
        egui::Align2::LEFT_CENTER,
        monogram,
        egui::FontId::monospace(type_scale::META),
        t.ink_muted,
    );
}

fn render_project_card(
    ui: &mut egui::Ui,
    app: &mut App,
    proj: &ProjectInfo,
    card_w: f32,
    touch: bool,
    close: &mut bool,
) {
    let t = tokens::of(ui);
    let name = proj.name.clone();
    let inner_w = (card_w - space::SM * 2.0).max(96.0);
    // Short screens (a phone on its side): a lower picture so the whole card,
    // name included, fits without scrolling.
    let max_thumb = if shell::safe_rect(ui.ctx()).height() < 480.0 { 92.0 } else { 126.0 };
    let thumb_h = (inner_w * 0.58).clamp(60.0, max_thumb);
    let menu_btn_sz = if touch { Vec2::splat(36.0) } else { Vec2::splat(24.0) };

    // Top to bottom inside the card (the row of cards is horizontal, and the
    // card used to inherit it: the name ended up squeezed beside the picture).
    ui.allocate_ui_with_layout(Vec2::new(card_w, thumb_h + 62.0), egui::Layout::top_down(egui::Align::Min), |ui| {
        show_card(ui, &t, |ui| ui.vertical(|ui| {
            ui.set_width(inner_w);
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(inner_w, thumb_h), Sense::click());

            let mut drew_thumb = false;
            if let Some(thumb_path) = &proj.thumbnail {
                let key = format!("thumb_{}", proj.name);
                let handle_opt = app.project_thumbnails.entry(key).or_insert_with(|| {
                    let bytes = std::fs::read(thumb_path).ok()?;
                    let img = image::load_from_memory(&bytes).ok()?;
                    let rgba = img.to_rgba8();
                    let size = [rgba.width() as usize, rgba.height() as usize];
                    let color_image =
                        egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
                    Some(ui.ctx().load_texture(
                        format!("thumb_{}", proj.name),
                        color_image,
                        egui::TextureOptions::LINEAR,
                    ))
                });
                if let Some(handle) = handle_opt.as_ref() {
                    ui.painter().image(
                        handle.id(),
                        rect,
                        Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0)),
                        Color32::WHITE,
                    );
                    ui.painter().rect_stroke(
                        rect,
                        CornerRadius::same(radius::CTRL),
                        Stroke::new(1.0, t.hairline),
                        egui::StrokeKind::Inside,
                    );
                    drew_thumb = true;
                }
            }
            if !drew_thumb {
                paint_neutral_project_placeholder(ui.painter(), rect, &proj.name, &t);
            }
            if resp.hovered() {
                ui.painter().rect_stroke(
                    rect,
                    CornerRadius::same(radius::CTRL),
                    Stroke::new(1.5, t.accent),
                    egui::StrokeKind::Inside,
                );
            }
            if resp.clicked() {
                app.open_project(&name);
                *close = true;
            }

            ui.add_space(space::XS);

            // Footer: name + relative time on the left (with a real width: inside
            // a right-to-left row they used to get almost none and broke into
            // «…», «1», «m»), compact `...` menu on the right.
            let text_w = (inner_w - menu_btn_sz.x - space::XS).max(40.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = space::XS;
                ui.allocate_ui_with_layout(
                    Vec2::new(text_w, menu_btn_sz.y),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_width(text_w);
                        ui.spacing_mut().item_spacing.y = 1.0;
                        let title = ui.add(
                            egui::Label::new(
                                RichText::new(&proj.name)
                                    .font(tokens::font_semibold(type_scale::BODY))
                                    .color(t.ink_primary),
                            )
                            .truncate()
                            .sense(Sense::click()),
                        );
                        if title.clicked() {
                            app.open_project(&name);
                            *close = true;
                        }
                        ui.add(
                            egui::Label::new(
                                RichText::new(format_relative_time(proj.modified))
                                    .size(type_scale::META)
                                    .color(t.ink_muted),
                            )
                            .truncate(),
                        );
                    },
                );
                let more_btn = icon_button(ui, Some(Icon::More), "", false, menu_btn_sz)
                    .on_hover_text(tr("More"));
                if touch {
                    if more_btn.clicked() {
                        app.projects_cache.touch_menu = Some(HomeTouchMenu::Card(name.clone()));
                    }
                } else {
                    egui::Popup::menu(&more_btn).show(|ui| {
                        ui.set_min_width(172.0);
                        if menu_row(ui, Some(Icon::Folder), tr("Open"), "", false, true).clicked() {
                            app.open_project(&name);
                            *close = true;
                            ui.close();
                        }
                        if menu_row(ui, Some(Icon::Edit), tr("Rename"), "", false, true).clicked() {
                            app.ui_state.rename_project_dialog = Some((name.clone(), name.clone()));
                            ui.close();
                        }
                        if menu_row(ui, Some(Icon::Duplicate), tr("Duplicate"), "", false, true).clicked() {
                            duplicate_project_action(app, &name);
                            ui.close();
                        }
                        if menu_row(ui, Some(Icon::Save), tr("Export Project Backup..."), "", false, true).clicked() {
                            app.open_project(&name);
                            Act::ExportBackup.run(app, ui.ctx());
                            *close = true;
                            ui.close();
                        }
                        hairline_sep(ui);
                        if menu_row(ui, Some(Icon::Trash), tr("Delete"), "", false, true).clicked() {
                            app.ui_state.delete_project_dialog = Some(name.clone());
                            ui.close();
                        }
                    });
                }
            });
        }));
    });
}

fn format_relative_time(timestamp: u64) -> String {
    if timestamp == 0 {
        return String::new();
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if now < timestamp {
        return tr("Just now").to_string();
    }
    let diff = now - timestamp;
    if diff < 60 {
        tr("Just now").to_string()
    } else if diff < 3600 {
        format!("{} min", diff / 60)
    } else if diff < 86400 {
        format!("{} h", diff / 3600)
    } else {
        format!("{} d", diff / 86400)
    }
}

// ---------------------------------------------------------------------------
// Modals for Home Screen actions
// ---------------------------------------------------------------------------

fn recovery_banner_card(app: &mut App, ui: &mut egui::Ui, close_home: &mut bool) {
    use crate::ui::icons::{self, Icon};
    use crate::ui::primitives::{primary_cta, secondary_button, show_card};
    use crate::ui::tokens::{self, space, type_scale};

    let Some((meta, _)) = app.pending_recovery.clone() else {
        return;
    };
    let t = tokens::of(ui);
    let has_saved_proj = !meta.project_name.is_empty()
        && crate::platform::projects_dir()
            .join(&meta.project_name)
            .exists();
    let ago = format_relative_time(meta.saved_unix);
    let title = if meta.project_name.is_empty() {
        format!("{} ({ago})", tr("Unsaved session recovered"))
    } else {
        format!("{} - {} ({ago})", tr("Unsaved session recovered"), meta.project_name)
    };

    show_card(ui, &t, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = space::SM;
            let (ic_r, _) = ui.allocate_exact_size(egui::Vec2::splat(16.0), egui::Sense::hover());
            icons::paint(ui.painter(), ic_r, Icon::Warning, t.warn);
            ui.label(
                RichText::new(title)
                    .font(tokens::font_semibold(type_scale::BODY))
                    .color(t.ink_primary),
            );
            if primary_cta(
                ui,
                Some(Icon::Undo),
                tr("Recover Session"),
                egui::Vec2::new(0.0, tokens::row_height(ui)),
            )
            .clicked()
            {
                app.recover_pending_session();
                *close_home = true;
            }
            if has_saved_proj
                && secondary_button(
                    ui,
                    Some(Icon::Folder),
                    tr("Open Last Saved"),
                    egui::Vec2::new(0.0, tokens::row_height(ui)),
                )
                .clicked()
            {
                app.open_last_saved_from_recovery();
                *close_home = true;
            }
            if secondary_button(
                ui,
                Some(Icon::Close),
                tr("Dismiss"),
                egui::Vec2::new(0.0, tokens::row_height(ui)),
            )
            .clicked()
            {
                app.dismiss_pending_recovery();
            }
        });
    });
}

fn floating_recovery_banner(app: &mut App, ctx: &egui::Context) {
    let rect = ctx.content_rect();
    let max_w = (rect.width() - 32.0).clamp(260.0, 620.0);
    let mut unused_close = false;
    egui::Area::new(egui::Id::unique("atlas_floating_recovery_banner"))
        .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 52.0))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            ui.set_max_width(max_w);
            recovery_banner_card(app, ui, &mut unused_close);
        });
}

fn rename_scene_modal(
    app: &mut App,
    ctx: &egui::Context,
    scene_idx: usize,
    mut name_input: String,
) {
    let mut close = false;
    let mut confirmed = false;

    egui::Modal::new(egui::Id::unique("rename_scene_modal")).show(ctx, |ui| {
        ui.heading(tr("Rename Scene"));
        ui.add_space(6.0);
        let resp = ui.text_edit_singleline(&mut name_input);
        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            confirmed = true;
        }
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui.button(tr("Rename")).clicked() || confirmed {
                app.rename_bundle_scene_at(scene_idx, &name_input);
                close = true;
            }
            if ui.button(tr("Cancel")).clicked() {
                close = true;
            }
        });
    });

    if confirmed || close || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        app.ui_state.rename_scene_dialog = None;
    } else {
        app.ui_state.rename_scene_dialog = Some((scene_idx, name_input));
    }
}

fn new_project_modal(app: &mut App, ctx: &egui::Context, mut name_input: String) {
    let mut close = false;
    let mut confirmed = false;

    egui::Modal::new(egui::Id::unique("new_project_modal")).show(ctx, |ui| {
        ui.heading(RichText::new(tr("New Project")).color(tokens::of(ui).accent));
        ui.label(tr("What is the name of the new project?"));
        ui.add_space(8.0);

        let resp = ui.text_edit_singleline(&mut name_input);
        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            confirmed = true;
        }

        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if ui.button(tr("Create")).clicked() || confirmed {
                let clean = clean_project_name(&name_input);
                app.open_project(&projects::unique_project_name(
                    &crate::platform::projects_dir(),
                    &clean,
                ));
                close = true;
            }
            if ui.button(tr("Cancel")).clicked() {
                close = true;
            }
        });
    });

    if confirmed || close || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        app.ui_state.new_project_dialog = None;
    } else {
        app.ui_state.new_project_dialog = Some(name_input);
    }
}

fn rename_project_modal(
    app: &mut App,
    ctx: &egui::Context,
    old_name: String,
    mut new_input: String,
) {
    let mut close = false;
    let mut confirmed = false;

    egui::Modal::new(egui::Id::unique("rename_project_modal")).show(ctx, |ui| {
        ui.heading(tr("Rename Project"));
        ui.label(format!("{}: \"{old_name}\"", tr("Current name")));
        ui.add_space(8.0);

        let resp = ui.text_edit_singleline(&mut new_input);
        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            confirmed = true;
        }

        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if ui.button(tr("Rename")).clicked() || confirmed {
                let root = crate::platform::projects_dir();
                match projects::rename_project(&root, &old_name, &new_input) {
                    Ok(renamed) => {
                        app.projects_cache.invalidate();
                        app.project_thumbnails.clear();
                        app.toast(format!("{}: {renamed}", tr("Project renamed")));
                        // If this was the open project, update app.file
                        if app.project_name().as_deref() == Some(&old_name) {
                            app.file = Some(root.join(&renamed).join("scene.atlas"));
                        }
                    }
                    Err(e) => app.toast(format!("{}: {e}", tr("Could not rename"))),
                }
                close = true;
            }
            if ui.button(tr("Cancel")).clicked() {
                close = true;
            }
        });
    });

    if confirmed || close || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        app.ui_state.rename_project_dialog = None;
    } else {
        app.ui_state.rename_project_dialog = Some((old_name, new_input));
    }
}

fn delete_project_modal(app: &mut App, ctx: &egui::Context, name: String) {
    let mut close = false;

    egui::Modal::new(egui::Id::unique("delete_project_modal")).show(ctx, |ui| {
        ui.heading(RichText::new(tr("Delete Project")).color(Color32::RED));
        ui.label(format!(
            "{} \"{name}\"? {}",
            tr("Delete"),
            tr("This cannot be undone.")
        ));
        ui.add_space(12.0);

        ui.horizontal(|ui| {
            if ui
                .button(RichText::new(tr("Delete")).color(Color32::RED))
                .clicked()
            {
                let root = crate::platform::projects_dir();
                if let Err(e) = projects::delete_project(&root, &name) {
                    app.toast(e);
                    return;
                }
                app.projects_cache.invalidate();
                app.project_thumbnails.clear();
                app.toast(format!("{}: \"{name}\"", tr("Project deleted")));
                if app.project_name().as_deref() == Some(&name) {
                    app.reset_startup();
                }
                close = true;
            }
            if ui.button(tr("Cancel")).clicked() {
                close = true;
            }
        });
    });

    if close || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        app.ui_state.delete_project_dialog = None;
    }
}

// ---------------------------------------------------------------------------
// Previous Versions ("Versiones anteriores")
// ---------------------------------------------------------------------------

fn versions_dialog(app: &mut App, ctx: &egui::Context) {
    let mut open = true;
    let pdir = app.project_dir();

    let win = egui::Window::new(tr("Previous Versions"))
        .open(&mut open)
        .default_size([460.0, 480.0])
        .collapsible(false);
    crate::ui::shell::mobile_constrain_window(ctx, win).show(ctx, |ui| {
            let Some(pdir) = pdir else {
                ui.label(RichText::new(tr("Open a project to see its previous versions.")).weak());
                return;
            };

            ui.label(
                RichText::new(tr("Tap a version to restore the project to how it was:")).weak(),
            );
            ui.add_space(6.0);

            let versions = projects::list_versions(&pdir);
            egui::ScrollArea::vertical()
                .max_height(200.0)
                .show(ui, |ui| {
                    if versions.is_empty() {
                        ui.label(
                            RichText::new(format!(
                                "{} ({} {} min)",
                                tr("No versions yet"),
                                tr("saved every"),
                                app.prefs.version_every_min
                            ))
                            .weak(),
                        );
                    } else {
                        for v in &versions {
                            let kb = (v.size_bytes / 1024).max(1);
                            let label = format!("{} - {} KB", v.timestamp_label, kb);
                            if secondary_button(ui, Some(Icon::Undo), &label, Vec2::ZERO).clicked() {
                                app.ui_state.restore_version_confirm =
                                    Some((v.path.clone(), label));
                            }
                        }
                    }
                });

            ui.add_space(10.0);
            ui.separator();
            ui.add_space(6.0);

            // Version interval settings
            ui.label(RichText::new(tr("Save a version every:")).strong());
            ui.horizontal_wrapped(|ui| {
                let intervals = [
                    (1, "1 min"),
                    (3, "3 min"),
                    (5, "5 min"),
                    (10, "10 min"),
                    (15, "15 min"),
                    (0, tr("Never")),
                ];
                for (m, lbl) in intervals {
                    let sel = app.prefs.version_every_min == m;
                    if ui.selectable_label(sel, lbl).clicked() {
                        app.prefs.version_every_min = m;
                    }
                }
            });

            ui.add_space(8.0);

            // Version retention settings
            ui.label(RichText::new(tr("Keep latest:")).strong());
            ui.horizontal(|ui| {
                let counts = [5, 10, 20, 50];
                for k in counts {
                    let sel = app.prefs.version_keep == k;
                    if ui.selectable_label(sel, format!("{k}")).clicked() {
                        app.prefs.version_keep = k;
                    }
                }
                ui.label(tr("versions"));
            });

            ui.add_space(10.0);
            ui.separator();
            ui.add_space(6.0);

            // Manual version trigger
            if secondary_button(ui, Some(Icon::Save), tr("Save a version now"), Vec2::ZERO)
                .clicked()
            {
                Act::SaveVersion.run(app, ctx);
            }
        });

    if !open {
        app.ui_state.versions_open = false;
    }
}

fn restore_version_modal(app: &mut App, ctx: &egui::Context, path: PathBuf, label: String) {
    let mut close = false;

    egui::Modal::new(egui::Id::unique("restore_version_modal")).show(ctx, |ui| {
        ui.heading(tr("Restore this version"));
        ui.label(format!("{}: \"{label}\".", tr("The project will revert to")));
        ui.label(
            RichText::new(tr(
                "The current state is saved as a new version and can be undone.",
            ))
            .weak(),
        );
        ui.add_space(12.0);

        ui.horizontal(|ui| {
            if ui.button(tr("Restore")).clicked() {
                app.restore_version_file(&path, &label);
                close = true;
            }
            if ui.button(tr("Cancel")).clicked() {
                close = true;
            }
        });
    });

    if close || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        app.ui_state.restore_version_confirm = None;
    }
}

// ---------------------------------------------------------------------------
// Model Library ("Biblioteca" and "Mis modelos")
// ---------------------------------------------------------------------------

fn library_dialog(app: &mut App, ctx: &egui::Context) {
    let mut open = true;
    let lib_root = crate::platform::library_dir();
    let downloads_root = crate::platform::downloads_dir();

    let win = egui::Window::new(tr("Model Library"))
        .open(&mut open)
        .default_size([620.0, 520.0])
        .collapsible(false);
    crate::ui::shell::mobile_constrain_window(ctx, win).show(ctx, |ui| {
            ui.label(RichText::new(tr("All models saved in your library, ready to use across any project.")).weak());
            ui.add_space(8.0);

            // Top action buttons
            ui.horizontal_wrapped(|ui| {
                if ui.button(tr("Download from Link...")).clicked() {
                    Act::Downloads.run(app, ctx);
                }
                ui.separator();
                ui.add(egui::TextEdit::singleline(&mut app.ui_state.library_filter).hint_text(tr("Search library...")));
            });

            ui.add_space(8.0);
            ui.separator();
            ui.add_space(6.0);

            let filter = app.ui_state.library_filter.trim().to_lowercase();

            egui::ScrollArea::vertical().show(ui, |ui| {
                // Section 1: "Mis modelos" (Saved objects with materials, textures, pose)
                let mut my_models = projects::list_library_items(&lib_root);
                if !filter.is_empty() {
                    my_models.retain(|m| m.name.to_lowercase().contains(&filter));
                }

                ui.label(RichText::new(format!("{} ({})", tr("My Models (with materials and pose)"), my_models.len())).strong().color(tokens::of(ui).accent));
                ui.add_space(4.0);

                if my_models.is_empty() {
                    ui.label(RichText::new(tr("Select an object in a project and click «Save to My Models» to store it here.")).weak());
                } else {
                    for item in my_models {
                        render_library_row(ui, app, &item.name, &item.dir, true, item.size_bytes);
                    }
                }

                ui.add_space(14.0);
                ui.separator();
                ui.add_space(6.0);

                // Section 2: Saved / Downloaded models
                let saved_files = list_saved_models(&downloads_root, &filter);
                ui.label(RichText::new(format!("{} ({})", tr("Saved and Downloaded Models"), saved_files.len())).strong().color(tokens::of(ui).accent));
                ui.add_space(4.0);

                if saved_files.is_empty() {
                    ui.label(RichText::new(tr("No downloaded models found. Download or import a model to save it here.")).weak());
                } else {
                    for (name, path, size) in saved_files {
                        render_library_row(ui, app, &name, &path, false, size);
                    }
                }
            });
        });

    if !open {
        app.ui_state.library_open = false;
    }
}

fn list_saved_models(downloads_dir: &Path, filter: &str) -> Vec<(String, PathBuf, u64)> {
    let mut list = Vec::new();
    let Ok(entries) = std::fs::read_dir(downloads_dir) else {
        return list;
    };

    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            continue;
        }
        let fname = p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        if fname.starts_with('.') || fname.is_empty() {
            continue;
        }
        if !filter.is_empty() && !fname.to_lowercase().contains(filter) {
            continue;
        }
        let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
        list.push((fname, p, size));
    }

    list.sort_by_cached_key(|a| a.0.to_lowercase());
    list
}

fn render_library_row(
    ui: &mut egui::Ui,
    app: &mut App,
    name: &str,
    path: &Path,
    is_my_model: bool,
    size_bytes: u64,
) {
    let kb = (size_bytes / 1024).max(1);
    let size_label = if kb > 1024 {
        format!("{:.1} MB", kb as f32 / 1024.0)
    } else {
        format!("{kb} KB")
    };

    let t = tokens::of(ui);
    ui.horizontal(|ui| {
        let (ic_r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
        icons::paint(
            ui.painter(),
            ic_r,
            if is_my_model { Icon::Mesh } else { Icon::Folder },
            t.ink_muted,
        );
        ui.label(RichText::new(name).strong());
        ui.label(RichText::new(format!("- {size_label}")).weak());

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if icon_button(ui, Some(Icon::Trash), "", false, Vec2::splat(26.0))
                .on_hover_text(tr("Delete"))
                .clicked()
            {
                app.ui_state.delete_library_dialog = Some((path.to_path_buf(), name.to_string()));
            }

            if secondary_button(ui, Some(Icon::Plus), tr("Use"), Vec2::ZERO).clicked() {
                if is_my_model {
                    app.add_from_library(path);
                } else {
                    app.use_downloaded_model(path);
                }
            }
        });
    });
    ui.separator();
}

fn save_to_library_modal(
    app: &mut App,
    ctx: &egui::Context,
    obj_id: atlas_core::scene::ObjId,
    mut name_input: String,
) {
    let mut close = false;
    let mut confirmed = false;

    egui::Modal::new(egui::Id::unique("save_to_library_modal")).show(ctx, |ui| {
        ui.heading(RichText::new(tr("Save to My Models")).color(tokens::of(ui).accent));
        ui.label(tr("Name for the object in your model library:"));
        ui.add_space(8.0);

        let resp = ui.text_edit_singleline(&mut name_input);
        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            confirmed = true;
        }

        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if ui.button(tr("Save")).clicked() || confirmed {
                app.save_object_to_library(obj_id, &name_input);
                close = true;
            }
            if ui.button(tr("Cancel")).clicked() {
                close = true;
            }
        });
    });

    if confirmed || close || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        app.ui_state.save_to_library_dialog = None;
    } else {
        app.ui_state.save_to_library_dialog = Some((obj_id, name_input));
    }
}

fn delete_library_modal(app: &mut App, ctx: &egui::Context, path: PathBuf, name: String) {
    let mut close = false;

    egui::Modal::new(egui::Id::unique("delete_library_modal")).show(ctx, |ui| {
        ui.heading(RichText::new(tr("Delete from Library")).color(Color32::RED));
        ui.label(format!(
            "{} \"{name}\"? {}",
            tr("Delete"),
            tr("This cannot be undone.")
        ));
        ui.add_space(12.0);

        ui.horizontal(|ui| {
            if ui
                .button(RichText::new(tr("Delete")).color(Color32::RED))
                .clicked()
            {
                let result = if path.is_dir() {
                    std::fs::remove_dir_all(&path)
                } else {
                    std::fs::remove_file(&path)
                };
                if let Err(e) = result {
                    app.toast(e.to_string());
                    return;
                }
                app.toast(format!("{}: \"{name}\"", tr("Deleted from library")));
                close = true;
            }
            if ui.button(tr("Cancel")).clicked() {
                close = true;
            }
        });
    });

    if close || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        app.ui_state.delete_library_dialog = None;
    }
}

// ---------------------------------------------------------------------------
// Downloads Window ("Descargas")
// ---------------------------------------------------------------------------

fn downloads_dialog(app: &mut App, ctx: &egui::Context) {
    let mut open = true;
    let downloads_root = crate::platform::downloads_dir();

    let win = egui::Window::new(tr("Direct Downloads"))
        .open(&mut open)
        .default_size([560.0, 440.0])
        .collapsible(false);
    crate::ui::shell::mobile_constrain_window(ctx, win).show(ctx, |ui| {
            ui.label(RichText::new(tr("Paste a direct HTTP or HTTPS link to a 3D model.")).weak());
            ui.add_space(8.0);

            // URL input & download trigger
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut app.ui_state.download_url_input)
                        .hint_text("https://...")
                        .desired_width((ui.available_width() - 110.0).max(100.0)),
                );
                let can_download =
                    !app.ui_state.downloading && !app.ui_state.download_url_input.trim().is_empty();
                if ui
                    .add_enabled(
                        can_download,
                        egui::Button::new(RichText::new(tr("Download")).strong().color(tokens::of(ui).accent)),
                    )
                    .clicked()
                {
                    app.start_direct_download();
                }
            });

            if let Some(status) = &app.ui_state.download_status {
                ui.add_space(4.0);
                ui.label(RichText::new(status).color(tokens::of(ui).accent));
            }

            // Desktop: catch what the web browser downloads.
            if !crate::platform::is_mobile() {
                ui.add_space(8.0);
                if ui
                    .checkbox(&mut app.prefs.catch_downloads, tr("Bring in models the browser downloads (Downloads folder)"))
                    .changed()
                {
                    app.download_watcher.reset();
                }
            }

            ui.add_space(12.0);
            ui.separator();
            ui.add_space(6.0);

            // Saved / downloaded files list
            ui.label(RichText::new(tr("Downloaded Files")).strong());
            ui.add_space(4.0);

            let saved = list_saved_models(&downloads_root, "");
            egui::ScrollArea::vertical()
                .max_height(240.0)
                .show(ui, |ui| {
                    if saved.is_empty() {
                        ui.label(RichText::new(tr("No files downloaded yet.")).weak());
                    } else {
                        for (name, path, size) in saved {
                            render_library_row(ui, app, &name, &path, false, size);
                        }
                    }
                });
        });

    if !open {
        app.ui_state.downloads_open = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_cache_avoids_per_frame_disk_scans() {
        let dir = std::env::temp_dir().join(format!(
            "atlas_home_cache_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p1 = projects::create_project(&dir, "StudioOne").unwrap();
        let _ = std::fs::write(p1.join("scene.atlas"), b"{}");

        let mut cache = ProjectsCache::default();
        cache.sync_home_open(true);
        for _ in 0..10 {
            let list = cache.list(&dir);
            assert_eq!(list.len(), 1);
            assert_eq!(list[0].name, "StudioOne");
        }
        assert_eq!(cache.scan_count(), 1, "Home must not rescan disk every frame");

        // Closing and re-opening Home triggers one fresh scan, then stays cached.
        let p2 = projects::create_project(&dir, "StudioTwo").unwrap();
        let _ = std::fs::write(p2.join("scene.atlas"), b"{}");
        cache.sync_home_open(false);
        cache.sync_home_open(true);
        assert_eq!(cache.list(&dir).len(), 2);
        assert_eq!(cache.list(&dir).len(), 2);
        assert_eq!(cache.scan_count(), 2);

        // Explicit invalidation (Refresh / mutation) triggers one fresh scan.
        cache.invalidate();
        assert_eq!(cache.list(&dir).len(), 2);
        assert_eq!(cache.scan_count(), 3);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
