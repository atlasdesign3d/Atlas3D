//! UI for Projects (Home screen), Previous Versions, Object Library ("Mis modelos"),
//! ZIP Backup Export/Import, and Direct Link Downloads.

use crate::actions::Act;
use crate::app::App;
use crate::ui::tokens;
use crate::tr;
use atlas_core::projects::{self, clean_project_name, ProjectInfo};
use eframe::egui::{self, Color32, RichText};
use std::path::{Path, PathBuf};

static CARD_HUES: [f32; 8] = [0.78, 0.6, 0.52, 0.08, 0.92, 0.36, 0.68, 0.0];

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
// Home Screen ("Inicio")
// ---------------------------------------------------------------------------

fn home_screen(app: &mut App, ctx: &egui::Context) {
    let mut close = false;
    let root = crate::platform::projects_dir();
    let mut projects = projects::list_projects(&root);

    // Filter projects
    let filter = app.ui_state.home_filter.trim().to_lowercase();
    if !filter.is_empty() {
        projects.retain(|p| p.name.to_lowercase().contains(&filter));
    }

    // Sort projects: 0: Recientes (default), 1: Nombre, 2: Antiguos
    match app.ui_state.home_order {
        1 => projects.sort_by_cached_key(|a| a.name.to_lowercase()),
        2 => projects.sort_by_key(|p| p.modified),
        _ => projects.sort_by_key(|a| std::cmp::Reverse(a.modified)),
    }

    let screen_rect = ctx.content_rect();
    let short_screen = screen_rect.height() < 600.0;
    let is_compact = screen_rect.width() < 800.0;
    let modal_width = (screen_rect.width() - 48.0).clamp(320.0, 920.0);
    let modal_height = (screen_rect.height() - 48.0).clamp(200.0, 680.0);

    egui::Modal::new(egui::Id::unique("home_screen")).show(ctx, |ui| {
        ui.set_width(modal_width);
        ui.set_height(modal_height);

        // Header: Logo, title, actions
        ui.horizontal(|ui| {
            ui.heading(RichText::new("ATLAS 3D").size(28.0).color(tokens::of(ui).accent).strong());
            ui.label(RichText::new(format!("v{}", crate::app::VERSION)).weak());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(format!("✕  {}", tr("Close"))).clicked() {
                    close = true;
                }
                ui.menu_button(format!("🌐  {}", tr("Language")), |ui| {
                    for l in atlas_core::i18n::Lang::ALL {
                        if ui.selectable_label(app.prefs.lang == l, l.native_name()).clicked() {
                            app.prefs.lang = l;
                            atlas_core::i18n::set_lang(l);
                            ui.close();
                        }
                    }
                });
            });
        });

        ui.label(RichText::new(tr("3D creation studio · model, animate and render")).weak());
        if app.pending_recovery.is_some() {
            ui.add_space(6.0);
            recovery_banner_card(app, ui, &mut close);
        }
        ui.add_space(8.0);

        // Action buttons
        ui.horizontal_wrapped(|ui| {
            let btn_size = egui::vec2(if is_compact { 130.0 } else { 160.0 }, 40.0);

            if ui
                .add_sized(
                    btn_size,
                    egui::Button::new(
                        RichText::new(format!("➕ {}", tr("New Project")))
                            .strong()
                            .color(tokens::of(ui).accent),
                    ),
                )
                .clicked()
            {
                Act::New.run(app, ctx);
            }

            if ui
                .add_sized(
                    btn_size,
                    egui::Button::new(format!("📥 {}", tr("Import Model…"))),
                )
                .clicked()
            {
                Act::Import.run(app, ctx);
                close = true;
            }

            if ui
                .add_sized(
                    btn_size,
                    egui::Button::new(format!("🗀 {}", tr("Model Library"))),
                )
                .clicked()
            {
                Act::Library.run(app, ctx);
            }

            if ui
                .add_sized(
                    btn_size,
                    egui::Button::new(format!("🌐 {}", tr("Downloads"))),
                )
                .clicked()
            {
                Act::Downloads.run(app, ctx);
            }

            if short_screen {
                ui.menu_button(tr("More"), |ui| {
                    home_secondary_actions(ui, app, ctx, &mut close);
                });
            }
        });

        if !short_screen {
            ui.horizontal_wrapped(|ui| {
                home_secondary_actions(ui, app, ctx, &mut close);
            });
        }
        ui.add_space(12.0);
        ui.separator();
        ui.add_space(6.0);

        // Search & Order row
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(tr("Recent Projects")).strong().size(15.0));
            ui.add_space(12.0);
            ui.label("🔍");
            ui.add(
                egui::TextEdit::singleline(&mut app.ui_state.home_filter)
                    .hint_text(tr("Search projects…"))
                    .desired_width(180.0),
            );

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let orders = [(2, tr("Oldest")), (1, tr("Name")), (0, tr("Recent"))];
                for (ord, label) in orders {
                    let sel = app.ui_state.home_order == ord;
                    if ui.selectable_label(sel, label).clicked() {
                        app.ui_state.home_order = ord;
                    }
                }
                ui.label(RichText::new(tr("Order:")).weak());
            });
        });

        ui.add_space(8.0);

        // Projects Grid
        egui::ScrollArea::vertical()
            .max_height((modal_height - 210.0).max(90.0))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for recent in app
                    .prefs
                    .recent
                    .clone()
                    .iter()
                    .filter(|p| !std::path::Path::new(p).starts_with(&root))
                {
                    let name = std::path::Path::new(recent)
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy();
                    if ui.button(format!("{}: {name}", tr("Recent"))).clicked() {
                        if app.is_dirty() {
                            app.ui_state.confirm =
                                Some(crate::app::Confirm::OpenPath(recent.into()));
                        } else {
                            app.load_path(recent.into());
                        }
                        close = true;
                    }
                }
                if projects.is_empty() {
                    ui.add_space(24.0);
                    ui.vertical_centered(|ui| {
                        if app.ui_state.home_filter.is_empty() {
                            ui.label(
                                RichText::new(tr("No projects yet. Create a new one to start."))
                                    .weak()
                                    .size(16.0),
                            );
                            ui.add_space(8.0);
                            if ui.button(format!("➕ {}", tr("New Project"))).clicked() {
                                let suggested = projects::unique_project_name(&root, "Proyecto");
                                app.ui_state.new_project_dialog = Some(suggested);
                            }
                        } else {
                            ui.label(
                                RichText::new(tr("No projects match the search."))
                                    .weak()
                                    .size(15.0),
                            );
                        }
                    });
                    return;
                }

                let card_width = if is_compact { 180.0 } else { 220.0 };
                let card_height = if app.prefs.touch { 160.0 } else { 180.0 };
                let available_width = ui.available_width();
                let columns = ((available_width / (card_width + 24.0)).floor() as usize).max(1);

                egui::Grid::new("projects_cards_grid")
                    .spacing([12.0, 14.0])
                    .show(ui, |ui| {
                        for (i, proj) in projects.iter().enumerate() {
                            render_project_card(ui, app, proj, card_width, card_height, &mut close);
                            if (i + 1) % columns == 0 {
                                ui.end_row();
                            }
                        }
                    });
            });
    });

    if close || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        app.ui_state.welcome = false;
        app.ui_state.home_open = false;
        app.prefs.first_run_done = true;
    }
}

fn home_secondary_actions(ui: &mut egui::Ui, app: &mut App, ctx: &egui::Context, close: &mut bool) {
    for act in [
        Act::Open,
        Act::ExportBackup,
        Act::BatchBackup,
        Act::ImportBackup,
        Act::ImportUnity,
        Act::Preferences,
        Act::About,
    ] {
        if ui.button(tr(act.label())).clicked() {
            act.run(app, ctx);
            *close = matches!(act, Act::Open | Act::ExportBackup | Act::ImportBackup);
            ui.close();
        }
    }
    if let Some(path) = App::autosave_path() {
        if ui.button(tr("Recover Last Session")).clicked() {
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

fn render_project_card(
    ui: &mut egui::Ui,
    app: &mut App,
    proj: &ProjectInfo,
    width: f32,
    height: f32,
    close: &mut bool,
) {
    let name = proj.name.clone();
    let frame = egui::Frame::window(ui.style())
        .corner_radius(8.0)
        .inner_margin(6.0);

    frame.show(ui, |ui| {
        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_width(width);
            ui.set_height(height);

            // Thumbnail or styled colored initials placeholder
            let thumb_height = height - 70.0;
            let (rect, resp) =
                ui.allocate_exact_size(egui::vec2(width, thumb_height), egui::Sense::click());

            // Check if thumbnail file exists
            let mut drew_thumb = false;
            if let Some(thumb_path) = &proj.thumbnail {
                let key = format!("thumb_{}", proj.name);
                let handle = app.project_thumbnails.entry(key).or_insert_with(|| {
                    if let Ok(bytes) = std::fs::read(thumb_path) {
                        if let Ok(img) = image::load_from_memory(&bytes) {
                            let rgba = img.to_rgba8();
                            let size = [rgba.width() as usize, rgba.height() as usize];
                            let color_image =
                                egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
                            return ui.ctx().load_texture(
                                format!("thumb_{}", proj.name),
                                color_image,
                                egui::TextureOptions::LINEAR,
                            );
                        }
                    }
                    ui.ctx().load_texture(
                        "empty",
                        egui::ColorImage::example(),
                        egui::TextureOptions::NEAREST,
                    )
                });
                ui.painter().image(
                    handle.id(),
                    rect,
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
                drew_thumb = true;
            }

            if !drew_thumb {
                // Compute deterministic hue from project name
                let hash = proj
                    .name
                    .bytes()
                    .fold(0usize, |acc, b| acc.wrapping_add(b as usize));
                let hue = CARD_HUES[hash % CARD_HUES.len()];
                let base_color = egui::epaint::Hsva::new(hue, 0.65, 0.45, 1.0);
                ui.painter().rect_filled(rect, 6.0, base_color);

                // Draw initials
                let initials: String = proj
                    .name
                    .split_whitespace()
                    .filter_map(|w| w.chars().next())
                    .take(2)
                    .collect();
                let text = if initials.is_empty() {
                    "P".to_string()
                } else {
                    initials.to_uppercase()
                };
                ui.painter().text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    text,
                    egui::FontId::proportional(32.0),
                    Color32::WHITE,
                );
            }

            if resp.clicked() {
                app.open_project(&name);
                *close = true;
            }

            ui.add_space(4.0);

            // Project name label
            ui.horizontal(|ui| {
                let label = ui.add(
                    egui::Label::new(RichText::new(&proj.name).strong().size(14.0)).truncate(),
                );
                if label.clicked() {
                    app.open_project(&name);
                    *close = true;
                }
            });

            // Time / actions row
            ui.horizontal(|ui| {
                let time_text = format_relative_time(proj.modified);
                ui.label(RichText::new(time_text).weak().size(11.0));

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.menu_button("…", |ui| {
                        if ui.button(format!("🗁  {}", tr("Open"))).clicked() {
                            app.open_project(&name);
                            *close = true;
                            ui.close();
                        }
                        if ui.button(format!("✏  {}", tr("Rename"))).clicked() {
                            app.ui_state.rename_project_dialog = Some((name.clone(), name.clone()));
                            ui.close();
                        }
                        if ui.button(format!("❐  {}", tr("Duplicate"))).clicked() {
                            let root = crate::platform::projects_dir();
                            match projects::duplicate_project(&root, &name) {
                                Ok(copy) => {
                                    app.toast(format!("{}: {copy}", tr("Project duplicated")))
                                }
                                Err(e) => app.toast(format!("{}: {e}", tr("Could not duplicate"))),
                            }
                            ui.close();
                        }
                        ui.separator();
                        if ui
                            .button(
                                RichText::new(format!("🗑  {}", tr("Delete"))).color(Color32::RED),
                            )
                            .clicked()
                        {
                            app.ui_state.delete_project_dialog = Some(name.clone());
                            ui.close();
                        }
                    });
                });
            });
        });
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
        ui.label(format!("{}: «{old_name}»", tr("Current name")));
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
            "{} «{name}»? {}",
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
                app.toast(format!("{}: «{name}»", tr("Project deleted")));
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

    egui::Window::new(format!("⟲ {}", tr("Previous Versions")))
        .open(&mut open)
        .default_size([460.0, 480.0])
        .collapsible(false)
        .show(ctx, |ui| {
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
                            let label = format!("{} · {} KB", v.timestamp_label, kb);
                            if ui.button(format!("⟲  {label}")).clicked() {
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
            if ui
                .button(format!("💾  {}", tr("Save a version now")))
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
        ui.label(format!("{}: «{label}».", tr("The project will revert to")));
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

    egui::Window::new(format!("🗀 {}", tr("Model Library")))
        .open(&mut open)
        .default_size([620.0, 520.0])
        .collapsible(false)
        .show(ctx, |ui| {
            ui.label(RichText::new(tr("All models saved in your library, ready to use across any project.")).weak());
            ui.add_space(8.0);

            // Top action buttons
            ui.horizontal(|ui| {
                if ui.button(format!("🌐  {}", tr("Download from Link…"))).clicked() {
                    Act::Downloads.run(app, ctx);
                }
                ui.separator();
                ui.label("🔍");
                ui.add(egui::TextEdit::singleline(&mut app.ui_state.library_filter).hint_text(tr("Search library…")));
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

    ui.horizontal(|ui| {
        let icon = if is_my_model { "👤" } else { "📦" };
        ui.label(RichText::new(icon).size(16.0));
        ui.label(RichText::new(name).strong());
        ui.label(RichText::new(format!("· {size_label}")).weak());

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button(RichText::new("🗑").color(Color32::RED)).clicked() {
                app.ui_state.delete_library_dialog = Some((path.to_path_buf(), name.to_string()));
            }

            if ui
                .button(
                    RichText::new(format!("➕ {}", tr("Use")))
                        .strong()
                        .color(tokens::of(ui).accent),
                )
                .clicked()
            {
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
            "{} «{name}»? {}",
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
                app.toast(format!("{}: «{name}»", tr("Deleted from library")));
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

    egui::Window::new(format!("🌐 {}", tr("Direct Downloads")))
        .open(&mut open)
        .default_size([560.0, 440.0])
        .collapsible(false)
        .show(ctx, |ui| {
            ui.label(RichText::new(tr("Paste a direct HTTP or HTTPS link to a 3D model.")).weak());
            ui.add_space(8.0);

            // URL input & download trigger
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut app.ui_state.download_url_input)
                        .hint_text("https://…")
                        .desired_width(ui.available_width() - 110.0),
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
