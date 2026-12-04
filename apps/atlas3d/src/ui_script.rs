//! Script editor + console window and the add-ons list.
//!
//! The scripting API itself lives in `atlas_core::script`; this file only
//! connects it to the app: running on the live scene (one undo step),
//! showing output, and loading add-ons from the add-ons folder.

use crate::app::{App, Mode};
use crate::ui::tokens;
use crate::tr;
use atlas_core::addon::{self, Addon};
use atlas_core::script::{self, Options, Session};
use eframe::egui::{self, Color32, RichText};
use std::path::PathBuf;

#[derive(Default)]
pub struct State {
    pub open: bool,
    pub editor: String,
    /// Name used by "Save as add-on".
    pub name: String,
    pub input: String,
    /// Console lines; `true` marks an error.
    pub log: Vec<(String, bool)>,
    pub history: Vec<String>,
    session: Session,
    pub addons: Vec<Addon>,
    loaded: bool,
    focus_console: bool,
}

pub fn addons_dir() -> Option<PathBuf> {
    crate::platform::storage_dir().map(|d| d.join("addons"))
}

pub fn reload(app: &mut App) {
    app.script.addons = addons_dir().map(|d| addon::scan(&d)).unwrap_or_default();
    app.script.loaded = true;
}

pub fn ensure_loaded(app: &mut App) {
    if !app.script.loaded {
        reload(app);
    }
}

pub fn open_editor(app: &mut App, console: bool) {
    app.script.open = true;
    app.script.focus_console = console;
}

fn options(app: &App) -> Options {
    Options { project_dir: app.file.as_ref().and_then(|f| f.parent().map(|p| p.to_path_buf())), files_anywhere: false }
}

/// Run a script on the live scene. Changes become one undo step; if the
/// script fails nothing changes. Returns `true` on success.
pub fn run_source(app: &mut App, src: &str, opts: &Options, console: bool, title: &str) -> bool {
    if app.mode != Mode::Object {
        app.toast(tr("Go back to Object Mode to run scripts"));
        return false;
    }
    let mut session = std::mem::take(&mut app.script.session);
    // Add-ons and the editor start clean; only the console keeps variables.
    let mut fresh = Session::default();
    let used = if console { &mut session } else { &mut fresh };
    let out = script::run(src, &app.scene, &app.selection, app.frame, opts, used, console);
    app.script.session = session;
    for l in out.output {
        app.script.log.push((l, false));
    }
    for t in out.toasts {
        app.toast(t);
    }
    let ok = out.error.is_none();
    match out.error {
        Some(e) => {
            app.script.log.push((format!("{title}: {e}"), true));
            app.toast(format!("{} {title}", tr("Script error in")));
        }
        None => {
            if out.scene != app.scene {
                app.scene = out.scene;
                app.selection = out.selection;
                app.frame = out.frame;
                app.label(&format!("Script: {title}"));
            }
        }
    }
    let excess = app.script.log.len().saturating_sub(500);
    app.script.log.drain(..excess);
    ok
}

/// Run the text in the editor (Alt+P).
pub fn run_editor(app: &mut App) {
    app.script.open = true;
    let src = app.script.editor.clone();
    let opts = options(app);
    let title = if app.script.name.is_empty() { tr("Script").to_string() } else { app.script.name.clone() };
    if run_source(app, &src, &opts, false, &title) {
        app.toast(tr("Script finished"));
    }
}

/// Run one add-on (from the menu or the F3 search).
pub fn run_addon(app: &mut App, i: usize) {
    let Some(a) = app.script.addons.get(i).cloned() else { return };
    // Pick up edits made to the file since the last scan.
    let src = std::fs::read_to_string(&a.path).unwrap_or(a.source.clone());
    let mut opts = options(app);
    opts.files_anywhere = a.wants_files && app.prefs.addons_files.contains(&a.id);
    if run_source(app, &src, &opts, false, &a.name) {
        app.toast(format!("{}: {}", a.name, tr("done")));
    }
}

pub fn enabled_addons(app: &App) -> Vec<usize> {
    (0..app.script.addons.len()).filter(|i| app.prefs.addons_on.contains(&app.script.addons[*i].id)).collect()
}

/// Items of the "Scripting" menu (desktop menu bar and the phone menu).
pub fn menu_items(ui: &mut egui::Ui, app: &mut App) {
    use crate::actions::Act;
    for a in [Act::ScriptEditor, Act::ScriptConsole, Act::RunScript] {
        crate::panels::act_button(ui, app, a, true);
    }
    ui.separator();
    ensure_loaded(app);
    let on = enabled_addons(app);
    if on.is_empty() {
        ui.label(RichText::new(tr("No add-ons enabled")).weak());
    }
    for i in on {
        let a = &app.script.addons[i];
        let r = ui.button(format!("⚙  {}", a.name));
        let r = if a.description.is_empty() { r } else { r.on_hover_text(a.description.clone()) };
        if r.clicked() {
            ui.close();
            run_addon(app, i);
        }
    }
    ui.separator();
    for a in [Act::Addons, Act::ReloadAddons] {
        crate::panels::act_button(ui, app, a, true);
    }
}

fn save_as_addon(app: &mut App) {
    let Some(dir) = addons_dir() else { return };
    let stem = addon::file_stem(if app.script.name.is_empty() { "my_script" } else { &app.script.name });
    let mut text = app.script.editor.clone();
    // Give new add-ons a header so they show a proper name in the lists.
    if !text.trim_start().starts_with("//") {
        let title = if app.script.name.trim().is_empty() { stem.replace('_', " ") } else { app.script.name.trim().to_string() };
        text = format!("// name: {title}\n// description: \n\n{text}");
    }
    let res = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(dir.join(format!("{stem}.rhai")), text));
    match res {
        Ok(()) => {
            reload(app);
            if !app.prefs.addons_on.contains(&stem) {
                app.prefs.addons_on.push(stem.clone());
            }
            app.toast(format!("{} {stem}.rhai", tr("Saved add-on")));
        }
        Err(e) => app.toast(format!("{}: {e}", tr("Could not save"))),
    }
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    if !app.script.open {
        return;
    }
    ensure_loaded(app);
    // Alt+P also works while typing in the editor.
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::ALT, egui::Key::P)) {
        run_editor(app);
    }
    let rect = crate::ui::shell::safe_rect(ctx);
    let size = egui::vec2((rect.width() - 16.0).clamp(160.0, 680.0), (rect.height() - 16.0).clamp(120.0, 560.0));
    let mut open = true;
    let win = egui::Window::new(tr("Scripts"))
        .open(&mut open)
        .default_size(size)
        .max_size(rect.size() - egui::vec2(8.0, 8.0))
        .constrain_to(rect);
    crate::ui::shell::mobile_constrain_window(ctx, win).show(ctx, |ui| contents(app, ui));
    app.script.open = open;
}

fn contents(app: &mut App, ui: &mut egui::Ui) {
    if app.prefs.touch {
        ui.spacing_mut().interact_size.y = app.prefs.touch_button_size.min(44.0);
    }
    ui.horizontal_wrapped(|ui| {
        let t = tokens::of(ui);
        let run_tip = if crate::ui::shell::is_touch_ui(ui.ctx()) {
            tr("Run the script").to_string()
        } else {
            format!("{} (Alt+P)", tr("Run the script"))
        };
        if ui.add(egui::Button::new(RichText::new(tr("Run")).strong().color(t.cta_ink)).fill(t.cta_bg)).on_hover_text(run_tip).clicked() {
            run_editor(app);
        }
        if ui.button(tr("New")).clicked() {
            app.script.editor.clear();
            app.script.name.clear();
        }
        ui.menu_button(tr("Open"), |ui| {
            if ui.button(tr("Example: Row of Cubes")).clicked() {
                app.script.editor = addon::EXAMPLE.to_string();
                app.script.name = "row_of_cubes".into();
                ui.close();
            }
            ui.separator();
            if app.script.addons.is_empty() {
                ui.label(RichText::new(tr("No add-ons found")).weak());
            }
            for a in app.script.addons.clone() {
                if ui.button(&a.name).clicked() {
                    app.script.editor = std::fs::read_to_string(&a.path).unwrap_or(a.source);
                    app.script.name = a.id;
                    ui.close();
                }
            }
        });
        ui.add(egui::TextEdit::singleline(&mut app.script.name).hint_text(tr("Script name")).desired_width(110.0));
        if ui.button(tr("Save as add-on")).on_hover_text(tr("Saves the script in the add-ons folder so it appears in the Scripting menu and in the search")).clicked() {
            save_as_addon(app);
        }
    });
    ui.separator();
    let avail = ui.available_height();
    let editor_h = (avail * 0.5).max(60.0);
    egui::ScrollArea::vertical().id_salt("script_editor").max_height(editor_h).auto_shrink([false, false]).show(ui, |ui| {
        ui.add(
            egui::TextEdit::multiline(&mut app.script.editor)
                .code_editor()
                .hint_text(tr("Write a script here, for example: add_cube();"))
                .desired_rows(6)
                .desired_width(f32::INFINITY)
                .lock_focus(true),
        );
    });
    ui.separator();
    ui.horizontal(|ui| {
        ui.label(RichText::new(tr("Console")).strong());
        if ui.small_button(tr("Clear")).clicked() {
            app.script.log.clear();
        }
    });
    let input_h = ui.spacing().interact_size.y + 6.0;
    egui::ScrollArea::vertical().id_salt("script_log").stick_to_bottom(true).max_height((ui.available_height() - input_h).max(30.0)).auto_shrink([false, false]).show(ui, |ui| {
        for (line, is_err) in &app.script.log {
            let t = RichText::new(line).monospace();
            ui.label(if *is_err { t.color(Color32::from_rgb(255, 110, 110)) } else { t });
        }
    });
    let r = ui.add(
        egui::TextEdit::singleline(&mut app.script.input)
            .code_editor()
            .hint_text(tr("Type a command and press Enter, e.g. objects()"))
            .desired_width(f32::INFINITY),
    );
    if std::mem::take(&mut app.script.focus_console) {
        r.request_focus();
    }
    if r.has_focus() && ui.input(|i| i.key_pressed(egui::Key::ArrowUp)) {
        if let Some(last) = app.script.history.last() {
            if app.script.input.is_empty() {
                app.script.input = last.clone();
            }
        }
    }
    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
        let line = std::mem::take(&mut app.script.input);
        if !line.trim().is_empty() {
            app.script.log.push((format!("> {line}"), false));
            let opts = options(app);
            run_source(app, &line, &opts, true, tr("Console"));
            app.script.history.push(line);
        }
        r.request_focus();
    }
}

/// The "Add-ons" section of Preferences.
pub fn prefs_section(app: &mut App, ui: &mut egui::Ui) {
    ensure_loaded(app);
    ui.add_space(6.0);
    egui::CollapsingHeader::new(RichText::new(format!("⚙ {}", tr("Add-ons"))).strong()).default_open(true).show(ui, |ui| {
        if let Some(dir) = addons_dir() {
            ui.label(RichText::new(format!("{}: {}", tr("Folder"), dir.display())).weak().small());
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button(format!("⟳ {}", tr("Reload Add-ons"))).clicked() {
                reload(app);
            }
            #[cfg(not(target_os = "android"))]
            if ui.button(format!("🗁 {}", tr("Open folder"))).clicked() {
                if let Some(dir) = addons_dir() {
                    let _ = std::fs::create_dir_all(&dir);
                    open_folder(&dir);
                }
            }
            if ui.button(format!("+ {}", tr("Create example add-on"))).clicked() {
                if let Some(dir) = addons_dir() {
                    let _ = std::fs::create_dir_all(&dir);
                    let _ = std::fs::write(dir.join("row_of_cubes.rhai"), addon::EXAMPLE);
                    reload(app);
                }
            }
        });
        if app.script.addons.is_empty() {
            ui.label(RichText::new(tr("No add-ons found. Put .rhai scripts in the folder above.")).weak());
        }
        for a in app.script.addons.clone() {
            ui.separator();
            let mut on = app.prefs.addons_on.contains(&a.id);
            let title = if a.version.is_empty() { a.name.clone() } else { format!("{}  v{}", a.name, a.version) };
            if ui.checkbox(&mut on, RichText::new(title).strong()).changed() {
                app.prefs.addons_on.retain(|x| x != &a.id);
                if on {
                    app.prefs.addons_on.push(a.id.clone());
                }
            }
            if !a.description.is_empty() {
                ui.label(&a.description);
            }
            if !a.author.is_empty() {
                ui.label(RichText::new(format!("{}: {}", tr("Author"), a.author)).weak().small());
            }
            if a.wants_files {
                let mut ok = app.prefs.addons_files.contains(&a.id);
                if ui.checkbox(&mut ok, RichText::new(tr("Allow it to read and write any file")).color(Color32::from_rgb(240, 180, 80))).changed() {
                    app.prefs.addons_files.retain(|x| x != &a.id);
                    if ok {
                        app.prefs.addons_files.push(a.id.clone());
                    }
                }
            }
        }
    });
}

#[cfg(not(target_os = "android"))]
fn open_folder(dir: &std::path::Path) {
    let cmd = if cfg!(target_os = "windows") {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(cmd).arg(dir).spawn();
}
