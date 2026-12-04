//! Advanced selection panel: same type / colour / name, isolate, saved
//! selection sets and "drop onto surface". Big buttons so it works with a
//! finger; every command is also an `Act` (menus, F3 search, shortcuts).
use crate::actions::Act;
use crate::app::{App, Mode};
use crate::panels::act_button;
use crate::tr;
use atlas_core::scene::ObjId;
use atlas_core::selection;
use eframe::egui::{self, RichText};

/// Panel state (not saved in the scene).
#[derive(Clone, Debug, Default)]
pub struct SelUi {
    pub open: bool,
    pub name: String,
    pub set_name: String,
    pub focus_name: bool,
}

impl App {
    /// Replace the selection by `ids` (the last one becomes active) and say how many.
    fn select_set(&mut self, ids: Vec<ObjId>, what: &str) {
        if ids.is_empty() {
            self.toast(format!("{} ({what})", tr("Nothing to select")));
            return;
        }
        let n = ids.len();
        self.selection = ids;
        self.toast(format!("{n} {} · {what}", tr("selected")));
    }

    pub fn select_same_kind(&mut self) {
        if let Some(id) = self.active() {
            let ids = selection::same_kind(&self.scene, id);
            self.select_set(ids, tr("same type"));
        }
    }

    pub fn select_same_color(&mut self) {
        if let Some(id) = self.active() {
            let ids = selection::same_color(&self.scene, id);
            self.select_set(ids, tr("same colour"));
        }
    }

    pub fn select_by_name(&mut self) {
        let q = self.ui_state.sel.name.clone();
        let ids = selection::by_name(&self.scene, &q);
        self.select_set(ids, &format!("«{}»", q.trim()));
    }

    pub fn toggle_isolate(&mut self) {
        if !self.scene.isolated_hidden.is_empty() {
            let n = selection::end_isolate(&mut self.scene);
            self.toast(format!("{n} {}", tr("objects visible again")));
            self.label("Isolate");
            return;
        }
        let keep = self.selection.clone();
        if keep.is_empty() {
            self.toast(tr("Select what you want to see alone"));
            return;
        }
        let n = selection::isolate(&mut self.scene, &keep);
        self.toast(format!("{} · {n}", tr("Isolated: only the selection is visible (press again to show all)")));
        self.label("Isolate");
    }

    pub fn save_selection_set(&mut self) {
        let name = if self.ui_state.sel.set_name.trim().is_empty() {
            format!("{} {}", tr("Set"), self.scene.sel_sets.len() + 1)
        } else {
            self.ui_state.sel.set_name.clone()
        };
        let ids = self.selection.clone();
        if selection::save_set(&mut self.scene, &name, &ids) {
            self.ui_state.sel.set_name.clear();
            self.toast(format!("{} «{}»", tr("Selection set saved"), name.trim()));
            self.label("Save Selection Set");
        }
    }

    pub fn drop_selection_to_surface(&mut self) {
        let ids = self.selection.clone();
        let n = selection::drop_to_surface(&mut self.scene, &ids);
        self.toast(tr(if n > 0 { "Placed on the surface" } else { "Nothing below" }));
        if n > 0 {
            self.label("Drop to Surface");
        }
    }
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    if !app.ui_state.sel.open {
        return;
    }
    let mut open = true;
    let touch = app.prefs.touch;
    let win = egui::Window::new(tr("Advanced Selection")).open(&mut open).default_pos([60.0, 90.0]).resizable(false);
    crate::ui::shell::mobile_constrain_compact_dialog(ctx, win).show(ctx, |ui| {
        if touch {
            ui.spacing_mut().button_padding = egui::vec2(10.0, 9.0);
        }
        let objects = app.mode == Mode::Object;
        ui.label(RichText::new(format!("{}: {}", tr("Selected"), app.selection.len())).weak());
        ui.horizontal_wrapped(|ui| {
            for a in [Act::SelectAll, Act::SelectInvert, Act::SelectSameKind, Act::SelectSameColor] {
                act_button(ui, app, a, false);
            }
        });
        ui.separator();
        ui.label(tr("By name"));
        ui.horizontal(|ui| {
            let r = ui.add(egui::TextEdit::singleline(&mut app.ui_state.sel.name).hint_text(tr("Part of the name")).desired_width(150.0));
            if std::mem::take(&mut app.ui_state.sel.focus_name) {
                r.request_focus();
            }
            let go = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (ui.add_enabled(objects, egui::Button::new(tr("Select"))).clicked() || go) && objects {
                app.select_by_name();
            }
        });
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            for a in [Act::Hide, Act::UnhideAll, Act::IsolateToggle, Act::DropToSurface] {
                act_button(ui, app, a, false);
            }
        });
        ui.separator();
        ui.label(tr("Selection sets"));
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut app.ui_state.sel.set_name).hint_text(tr("Set name")).desired_width(150.0));
            act_button(ui, app, Act::SaveSelectionSet, false);
        });
        let mut pick = None;
        let mut del = None;
        for (i, s) in app.scene.sel_sets.iter().enumerate() {
            ui.horizontal(|ui| {
                if ui.button(format!("{} ({})", s.name, s.ids.len())).clicked() {
                    pick = Some(i);
                }
                if ui.small_button("🗑").on_hover_text(tr("Delete set")).clicked() {
                    del = Some(i);
                }
            });
        }
        if let Some(i) = pick {
            let ids = selection::set_members(&app.scene, i);
            let name = app.scene.sel_sets[i].name.clone();
            app.select_set(ids, &format!("«{name}»"));
        }
        if let Some(i) = del {
            app.scene.sel_sets.remove(i);
            app.label("Delete Selection Set");
        }
    });
    app.ui_state.sel.open = open;
}
