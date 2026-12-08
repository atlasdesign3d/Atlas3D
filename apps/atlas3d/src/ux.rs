//! Comfort features of the interface: pie menus, workspace tabs, quick
//! favorites, the undo history window and the editors for shortcuts and
//! favorites that live in Preferences. The rules (layouts, key maps, pie
//! geometry) are in `atlas_core::ux`; every entry here runs an `Act`.

use crate::actions::{set_keymap, shortcut_to_combo, Act, Shortcut};
use crate::app::{App, Mode, PropsTab};
use crate::render::Shading;
use crate::tr;
use crate::ui::tokens;
use atlas_core::ux::{self, Workspace, WsMode, WsShading, WsTab, PIE_SLOTS};
use eframe::egui::{self, Color32, Key, Pos2, Rect, RichText, Sense, Vec2};

// ------------------------------------------------------------------ state

/// What a click or drag in the 3D view does while a drawing tool is on.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum DrawTool {
    #[default]
    None,
    Ruler,
    Annotate,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PieKind {
    Main,
    Mode,
    Shading,
    View,
}

impl PieKind {
    fn title(self) -> &'static str {
        match self {
            PieKind::Main => "Quick Menu",
            PieKind::Mode => "Mode",
            PieKind::Shading => "Shading",
            PieKind::View => "View",
        }
    }
    fn icon(self) -> &'static str {
        match self {
            PieKind::Main => "◔",
            PieKind::Mode => "⬢",
            PieKind::Shading => "◐",
            PieKind::View => "🎥",
        }
    }
}

#[derive(Clone, Copy)]
enum PieItem {
    Act(Act),
    Sub(PieKind),
}

/// Slots from the top, clockwise: N, NE, E, SE, S, SW, W, NW.
fn pie_items(kind: PieKind) -> [Option<PieItem>; PIE_SLOTS] {
    use Act::*;
    let a = |x| Some(PieItem::Act(x));
    match kind {
        PieKind::Main => [
            Some(PieItem::Sub(PieKind::Mode)),
            a(AddMenu),
            Some(PieItem::Sub(PieKind::Shading)),
            a(FrameSelected),
            a(Favorites),
            a(Undo),
            Some(PieItem::Sub(PieKind::View)),
            a(Search),
        ],
        PieKind::Mode => [a(ObjectMode), None, a(ToggleSculpt), a(FaceMode), a(UvEditor), a(VertexMode), a(ToggleEdit), None],
        PieKind::Shading => [a(ToggleXray), a(ToggleWireOnTop), a(ShadingSolid), a(CycleMatcap), a(ShadingMaterial), a(ToggleFaceOrientation), a(ShadingWire), a(ToggleStats)],
        PieKind::View => [a(ViewTop), a(ViewFront), a(ViewRight), a(ViewCamera), a(ViewBottom), a(ToggleOrtho), a(ViewLeft), a(ViewBack)],
    }
}

/// Is the item the current state (shown with a mark)?
fn item_active(app: &App, item: PieItem) -> bool {
    matches!(item, PieItem::Act(a) if act_active(app, a))
}

/// Is a toggle-like command currently on?
pub fn act_active(app: &App, a: Act) -> bool {
    use Act::*;
    match a {
        ObjectMode => app.mode == Mode::Object,
        ToggleEdit => app.mode == Mode::Edit,
        ToggleSculpt => app.mode == Mode::Sculpt,
        VertexMode => app.mode == Mode::Edit && app.sel_mode != crate::app::EditSelMode::Face,
        FaceMode => app.mode == Mode::Edit && app.sel_mode == crate::app::EditSelMode::Face,
        ShadingWire => app.shading == Shading::Wireframe,
        ShadingSolid => app.shading == Shading::Solid,
        ShadingMaterial => app.shading == Shading::Material,
        ToggleXray => app.xray,
        ToggleWireOnTop => app.prefs.overlays.wire_on_top,
        ToggleFaceOrientation => app.prefs.overlays.face_orientation,
        ToggleStats => app.prefs.overlays.stats,
        ToggleToaster => app.prefs.quality == Some(atlas_core::perf::Profile::Toaster),
        CycleMatcap => app.prefs.overlays.matcap > 0,
        ToolRuler => app.ui_state.ux.tool == DrawTool::Ruler,
        ToolAnnotate => app.ui_state.ux.tool == DrawTool::Annotate,
        ToggleOrtho => app.view.ortho,
        ToggleFrameThirds => app.scene.frame_guides.thirds,
        ToggleSafeZone => app.scene.frame_guides.safe,
        ViewCamera => app.camera_view,
        _ => false,
    }
}

pub struct PieState {
    kind: PieKind,
    center: Pos2,
    opened_at: f64,
    /// Key that opened it and is still held (flick to choose, then release).
    key: Option<Key>,
    /// Opened by a long press that is still down.
    touch: bool,
}

/// Which panel a workspace or selftest preset asks for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PanelHint {
    Close,
    Timeline,
    Properties,
    Outliner,
}

#[derive(Default)]
pub struct UxState {
    pie: Option<PieState>,
    /// A key that opened a pie and has not been released yet: ignored.
    suppress: Option<Key>,
    /// Edit Mode key (Tab): a tap toggles the mode, a hold opens the pie.
    tab_hold: Option<(Key, f64)>,
    pub favorites_at: Option<Pos2>,
    pub history_open: bool,
    /// Command whose shortcut is being recorded.
    pub capture: Option<String>,
    shortcut_filter: String,
    /// Area of the 3D view, so pies open on it and not on a menu.
    pub viewport: Option<Rect>,
    pub panel_hint: Option<PanelHint>,
    /// Preferences tab: 0 General, 1 Favorites, 2 Keyboard shortcuts.
    pub prefs_tab: u8,
    pub tool: DrawTool,
    /// Ruler points (up to 3: distance, then angle at the middle one).
    pub ruler: Vec<glam::Vec3>,
    pub stroke: Option<Vec<glam::Vec3>>,
}

// ------------------------------------------------------------------ pies

/// Where a popup opens: under the pointer if it is over the 3D view,
/// otherwise in the middle of the view.
pub fn popup_pos(app: &App, ctx: &egui::Context) -> Pos2 {
    let area = app.ui_state.ux.viewport.unwrap_or_else(|| ctx.content_rect());
    match ctx.pointer_latest_pos() {
        Some(p) if area.contains(p) => p,
        _ => area.center(),
    }
}

pub fn open_pie(app: &mut App, ctx: &egui::Context, kind: PieKind, key: Option<Key>) {
    let now = ctx.input(|i| i.time);
    let center = popup_pos(app, ctx);
    app.ui_state.ux.pie = Some(PieState { kind, center, opened_at: now, key, touch: false });
}

/// Long press on a touch screen: the quick pie, still under the finger.
pub fn open_pie_touch(app: &mut App, ctx: &egui::Context, at: Pos2) {
    let now = ctx.input(|i| i.time);
    app.ui_state.ux.pie = Some(PieState { kind: PieKind::Main, center: at, opened_at: now, key: None, touch: true });
}

fn is_pie_act(a: Act) -> bool {
    matches!(a, Act::PieMain | Act::PieMode | Act::PieShading | Act::PieView)
}

/// Called by the shortcut handler right after a command ran with `key`.
pub fn after_shortcut(app: &mut App, a: Act, key: Key) {
    if is_pie_act(a) {
        if let Some(p) = app.ui_state.ux.pie.as_mut() {
            p.key = Some(key);
        }
    }
}

/// The Edit Mode key was pressed: wait to see if it is a tap or a hold.
pub fn start_tab_hold(app: &mut App, ctx: &egui::Context, key: Key) {
    app.ui_state.ux.tab_hold = Some((key, ctx.input(|i| i.time)));
}

/// Should the shortcut handler stay quiet this frame?
pub fn shortcuts_blocked(app: &mut App, ctx: &egui::Context) -> bool {
    if !app.ui_state.prefs_open {
        app.ui_state.ux.capture = None;
    }
    let ux = &mut app.ui_state.ux;
    if let Some(k) = ux.suppress {
        if ctx.input(|i| i.key_down(k)) {
            return true;
        }
        ux.suppress = None;
    }
    ux.pie.is_some() || ux.capture.is_some() || ux.tab_hold.is_some() || app.node_editor.hover
}

/// Tap on Tab = toggle Edit Mode; hold = Mode pie.
pub fn tab_hold_step(app: &mut App, ctx: &egui::Context) {
    let Some((key, t0)) = app.ui_state.ux.tab_hold else { return };
    // egui moves the keyboard focus on Tab; that would silence every shortcut.
    ctx.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id);
        }
    });
    let (down, now) = ctx.input(|i| (i.key_down(key), i.time));
    if !down {
        app.ui_state.ux.tab_hold = None;
        if Act::ToggleEdit.enabled(app) {
            Act::ToggleEdit.run(app, ctx);
        }
    } else if now - t0 >= 0.25 {
        app.ui_state.ux.tab_hold = None;
        open_pie(app, ctx, PieKind::Mode, Some(key));
        if let Some(p) = app.ui_state.ux.pie.as_mut() {
            p.opened_at = t0;
        }
    } else {
        ctx.request_repaint_after(std::time::Duration::from_millis(30));
    }
}

fn clamp_to(v: f32, lo: f32, hi: f32) -> f32 {
    if lo > hi {
        (lo + hi) * 0.5
    } else {
        v.clamp(lo, hi)
    }
}

/// Draw the open pie menu and handle its input.
pub fn pie_window(app: &mut App, ctx: &egui::Context) {
    let Some(mut pie) = app.ui_state.ux.pie.take() else { return };
    let screen = ctx.content_rect();
    let area_rect = app.ui_state.ux.viewport.map(|r| r.intersect(screen)).filter(|r| r.is_positive()).unwrap_or(screen);
    let touch = app.prefs.touch || cfg!(target_os = "android");
    let btn = if touch { Vec2::new(136.0, 50.0) } else { Vec2::new(124.0, 38.0) };
    // The pie is an ellipse so that it fits a landscape phone.
    let ry = (area_rect.height() * 0.5 - btn.y * 0.5 - 6.0).clamp(58.0, 118.0);
    let rx = (ry * 1.5).max((btn.x + 8.0) / std::f32::consts::FRAC_1_SQRT_2).min((area_rect.width() * 0.5 - btn.x * 0.5 - 6.0).max(btn.x));
    pie.center = Pos2::new(
        clamp_to(pie.center.x, area_rect.left() + rx + btn.x * 0.5 + 4.0, area_rect.right() - rx - btn.x * 0.5 - 4.0),
        clamp_to(pie.center.y, area_rect.top() + ry + btn.y * 0.5 + 4.0, area_rect.bottom() - ry - btn.y * 0.5 - 4.0),
    );
    let dead = 30.0;
    let items = pie_items(pie.kind);
    // Touch backends can clear the hover position on release. The release
    // event still carries the interaction position needed to choose a slot.
    let pointer = ctx.pointer_latest_pos().or_else(|| ctx.input(|i| i.pointer.interact_pos()));
    let hover = pointer.and_then(|p| ux::pie_slot(p.x - pie.center.x, p.y - pie.center.y, dead)).filter(|s| match items[*s] {
        Some(PieItem::Act(a)) => a.enabled(app),
        Some(PieItem::Sub(_)) => true,
        None => false,
    });
    let now = ctx.input(|i| i.time);

    // Drawing and clicks.
    let mut clicked = false;
    let mut cancelled = ctx.input(|i| i.key_pressed(Key::Escape));
    egui::Area::new(egui::Id::unique("pie_menu")).order(egui::Order::Foreground).fixed_pos(area_rect.min).show(ctx, |ui| {
        let (rect, resp) = ui.allocate_exact_size(area_rect.size(), Sense::click());
        let painter = ui.painter_at(rect);
        let t = tokens::of(ui);
        painter.rect_filled(rect, 0.0, Color32::from_black_alpha(96));
        if let Some(s) = hover {
            let (dx, dy) = ux::pie_dir(s);
            painter.line_segment([pie.center, pie.center + Vec2::new(dx * rx, dy * ry)], egui::Stroke::new(2.5, t.accent));
        }
        painter.circle(pie.center, dead, t.bg_panel, egui::Stroke::new(1.5, t.accent));
        let title = painter.layout(format!("{}\n{}", pie.kind.icon(), tr(pie.kind.title())), egui::FontId::proportional(12.0), t.ink_primary, dead * 2.0 - 6.0);
        painter.galley(pie.center - title.size() * 0.5, title, t.ink_primary);
        for (slot, item) in items.iter().enumerate() {
            let Some(item) = item else { continue };
            let (dx, dy) = ux::pie_dir(slot);
            let r = Rect::from_center_size(pie.center + Vec2::new(dx * rx, dy * ry), btn);
            let (label, icon, enabled) = match item {
                PieItem::Act(a) => (tr(a.label()), a.icon(), a.enabled(app)),
                PieItem::Sub(k) => (tr(k.title()), k.icon(), true),
            };
            let is_hover = hover == Some(slot);
            let active = item_active(app, *item);
            let fill = if active || is_hover { t.bg_active } else { t.bg_panel };
            let border = if is_hover {
                t.accent
            } else if active {
                t.accent_edge
            } else {
                t.hairline
            };
            let rad = egui::CornerRadius::same(8);
            painter.rect_filled(r, rad, fill);
            painter.rect_stroke(r, rad, egui::Stroke::new(if is_hover { 1.5 } else { 1.0 }, border), egui::StrokeKind::Inside);
            let color = if !enabled {
                t.ink_muted.gamma_multiply(0.55)
            } else if is_hover || active {
                t.ink_primary
            } else {
                t.ink_secondary
            };
            let suffix = if matches!(item, PieItem::Sub(_)) { " ›" } else { "" };
            let galley = painter.layout(format!("{icon} {label}{suffix}"), egui::FontId::proportional(13.0), color, btn.x - 10.0);
            painter.galley(r.center() - galley.size() * 0.5, galley, color);
        }
        clicked = resp.clicked();
        if resp.secondary_clicked() {
            cancelled = true;
        }
    });

    // Released the opening key / the long-pressing finger.
    let mut released = false;
    if let Some(k) = pie.key {
        if !ctx.input(|i| i.key_down(k)) {
            pie.key = None;
            released = true;
        }
    }
    if pie.touch && !ctx.input(|i| i.pointer.any_down()) {
        pie.touch = false;
        released = true;
    }
    let choose = if clicked || (released && hover.is_some()) { hover } else { None };
    let mut keep = true;
    if cancelled || (clicked && hover.is_none()) || (released && !touch && hover.is_none() && now - pie.opened_at > 0.35) {
        keep = false;
    }
    if let Some(slot) = choose {
        match items[slot] {
            Some(PieItem::Sub(k)) => {
                pie.kind = k;
                pie.opened_at = now;
                pie.key = None;
                pie.touch = false;
            }
            Some(PieItem::Act(a)) => {
                keep = false;
                a.run(app, ctx);
            }
            None => {}
        }
    }
    if keep {
        if app.ui_state.ux.pie.is_none() {
            app.ui_state.ux.pie = Some(pie);
        }
    } else if let Some(k) = pie.key {
        app.ui_state.ux.suppress = Some(k);
    }
    ctx.request_repaint();
}

// ------------------------------------------------------------------ workspaces

pub fn apply_workspace(app: &mut App, ws: Workspace) {
    let l = ws.layout();
    app.prefs.workspace = ws;
    app.prefs.show_toolbar = l.toolbar;
    app.prefs.show_sidebar = l.sidebar;
    app.prefs.show_timeline = l.timeline;
    app.prefs.adaptive_timeline = l.timeline;
    app.ui_state.props_tab = match l.tab {
        WsTab::Object => PropsTab::Object,
        WsTab::Modifiers => PropsTab::Modifiers,
        WsTab::Material => PropsTab::Material,
        WsTab::Data => PropsTab::Data,
        WsTab::Scene => PropsTab::Scene,
        WsTab::Render => PropsTab::Render,
    };
    if let Some(s) = l.shading {
        app.shading = match s {
            WsShading::Solid => Shading::Solid,
            WsShading::Material => Shading::Material,
        };
    }
    app.set_object_mode();
    match l.mode {
        WsMode::Object => {}
        WsMode::Edit => {
            if Act::ToggleEdit.enabled(app) {
                app.toggle_edit();
            }
            if app.mode != Mode::Edit {
                app.toast(tr("Select a mesh object to model it"));
            }
        }
        WsMode::Sculpt => {
            if Act::ToggleSculpt.enabled(app) {
                app.toggle_sculpt();
            }
            if app.mode != Mode::Sculpt {
                app.toast(tr("Select a mesh object to sculpt it"));
            }
        }
    }
    app.ui_state.ux.panel_hint = Some(match ws {
        Workspace::Animation => PanelHint::Timeline,
        Workspace::Render => PanelHint::Properties,
        _ => PanelHint::Close,
    });
}

// ------------------------------------------------------------------ favorites

/// Commands suggested when the favorites list is empty.
const SUGGESTED: [Act; 7] = [Act::Duplicate, Act::Extrude, Act::FrameSelected, Act::ToggleXray, Act::ShadeSmooth, Act::InsertKey, Act::RenderImage];

pub fn favorite_acts(app: &App) -> Vec<Act> {
    app.prefs.favorites.iter().filter_map(|id| Act::from_id(id)).collect()
}

/// Right-click menu of a command button.
pub fn favorite_menu(ui: &mut egui::Ui, app: &mut App, a: Act) {
    let id = a.id();
    let fav = ux::is_favorite(&app.prefs.favorites, &id);
    let text = if fav { format!("☆  {}", tr("Remove from Favorites")) } else { format!("★  {}", tr("Add to Favorites")) };
    if ui.button(text).clicked() {
        let now = ux::toggle_favorite(&mut app.prefs.favorites, &id);
        app.toast(format!("{}: {}", tr(if now { "Added to Favorites" } else { "Removed from Favorites" }), tr(a.label())));
        ui.close();
    }
    let sc = a.shortcut_text();
    if !sc.is_empty() {
        ui.label(RichText::new(format!("{}: {sc}", tr("Shortcut"))).weak());
    }
}

/// The Q popup: favorite commands, one click each.
pub fn favorites_popup(app: &mut App, ctx: &egui::Context) {
    let Some(at) = app.ui_state.ux.favorites_at else { return };
    let mut close = false;
    let favs = favorite_acts(app);
    let touch = app.prefs.touch || cfg!(target_os = "android");
    let area = egui::Area::new(egui::Id::unique("favorites_popup")).order(egui::Order::Foreground).fixed_pos(at).constrain(true).show(ctx, |ui| {
        egui::Frame::popup(ui.style()).show(ui, |ui| {
            ui.set_min_width(210.0);
            ui.label(RichText::new(format!("★ {}", tr("Favorites"))).strong());
            ui.separator();
            if favs.is_empty() {
                ui.label(RichText::new(tr("Nothing here yet. Right-click any command and choose “Add to Favorites”.")).weak());
                ui.add_space(4.0);
                if ui.button(tr("Add a few useful commands")).clicked() {
                    add_suggested(app);
                }
            }
            for a in favs {
                let size = Vec2::new(ui.available_width(), if touch { app.prefs.touch_button_size } else { 24.0 });
                let en = a.enabled(app);
                let b = egui::Button::new(format!("{}  {}", a.icon(), tr(a.label()))).shortcut_text(a.shortcut_text()).min_size(size);
                if ui.add_enabled(en, b).clicked() {
                    close = true;
                    a.run(app, ctx);
                }
            }
            ui.separator();
            if ui.small_button(format!("⚙ {}", tr("Edit favorites…"))).clicked() {
                app.ui_state.prefs_open = true;
                close = true;
            }
        });
    });
    if close || ctx.input(|i| i.key_pressed(Key::Escape)) || ctx.input(|i| i.pointer.any_pressed()) && !area.response.contains_pointer() && !egui::Popup::is_any_open(ctx) {
        app.ui_state.ux.favorites_at = None;
    }
}

// ------------------------------------------------------------------ undo history

/// Go back (`steps > 0`) or forward (`steps < 0`) in one jump.
fn jump_history(app: &mut App, steps: i32) {
    let mut last = String::new();
    for _ in 0..steps.abs() {
        let before = app.toasts.len();
        if steps > 0 {
            app.undo();
        } else {
            app.redo();
        }
        if let Some((t, _)) = app.toasts.last().filter(|_| app.toasts.len() >= before) {
            last = t.clone();
        }
    }
    app.toasts.clear();
    if !last.is_empty() {
        app.toast(last);
    }
}

pub fn history_window(app: &mut App, ctx: &egui::Context) {
    if !app.ui_state.ux.history_open {
        return;
    }
    let mut open = true;
    let undo: Vec<String> = app.history.labels().map(String::from).collect();
    let redo: Vec<String> = app.history.redo_labels().map(String::from).collect();
    let mut jump = None;
    let touch = app.prefs.touch || cfg!(target_os = "android");
    let max_h = (crate::ui::shell::safe_rect(ctx).height() - 100.0).clamp(120.0, 420.0);
    let win = egui::Window::new(tr("Undo History")).open(&mut open).default_width(300.0).min_width(280.0).resizable(true);
    crate::ui::shell::mobile_constrain_window(ctx, win).show(ctx, |ui| {
        ui.label(RichText::new(tr("Click a step to go back or forward to that point.")).weak());
        ui.separator();
        let row_h = if touch { app.prefs.touch_button_size } else { 22.0 };
        egui::ScrollArea::vertical().max_height(max_h).auto_shrink([true, true]).show(ui, |ui| {
            let size = Vec2::new(ui.available_width(), row_h);
            if ui.add_sized(size, egui::Button::selectable(undo.is_empty() && redo.is_empty(), format!("-  {}", tr("Original")))).clicked() {
                jump = Some(undo.len() as i32);
            }
            for (i, l) in undo.iter().enumerate() {
                let current = i + 1 == undo.len();
                let text = format!("{}  {}", if current { ">" } else { "*" }, tr(l));
                if ui.add_sized(size, egui::Button::selectable(current, text)).clicked() {
                    jump = Some((undo.len() - 1 - i) as i32);
                }
            }
            for (j, l) in redo.iter().enumerate() {
                let text = RichText::new(format!("-  {}", tr(l))).weak();
                if ui.add_sized(size, egui::Button::new(text)).on_hover_text(tr("Undone: click to redo")).clicked() {
                    jump = Some(-(j as i32 + 1));
                }
            }
        });
    });
    if let Some(n) = jump.filter(|n| *n != 0) {
        jump_history(app, n);
    }
    app.ui_state.ux.history_open = open;
}

// ------------------------------------------------------------------ preferences

fn same_shortcut(a: &Shortcut, b: &Shortcut) -> bool {
    a.key == b.key && a.mods.shift == b.mods.shift && a.mods.alt == b.mods.alt && (a.mods.command || a.mods.ctrl) == (b.mods.command || b.mods.ctrl)
}

/// Give `a` the key combination `new`; whatever else used it loses it.
fn assign_shortcut(app: &mut App, a: Act, new: Shortcut) {
    for other in Act::all() {
        if other == a || other.may_share_key(a) {
            continue;
        }
        if other.shortcut().is_some_and(|s| same_shortcut(&s, &new)) {
            app.prefs.keymap.clear(&other.id());
            app.toast(format!("{} {}", tr(other.label()), tr("lost this shortcut")));
        }
    }
    app.prefs.keymap.set(&a.id(), &shortcut_to_combo(&new));
    set_keymap(&app.prefs.keymap);
}

/// While recording: the next key press (with its modifiers) is the answer.
fn capture_step(app: &mut App, ctx: &egui::Context) {
    let Some(id) = app.ui_state.ux.capture.clone() else { return };
    let hit = ctx.input(|i| {
        i.events.iter().find_map(|e| match e {
            egui::Event::Key { key, pressed: true, modifiers, repeat: false, .. } => Some((*key, *modifiers)),
            _ => None,
        })
    });
    if let Some((key, mods)) = hit {
        app.ui_state.ux.capture = None;
        if key == Key::Escape {
            return;
        }
        if let Some(a) = Act::from_id(&id) {
            assign_shortcut(app, a, Shortcut { mods, key });
        }
    }
}

/// Tabs of the Preferences window: General, Favorites, and (on Desktop) Shortcuts.
pub fn prefs_tabs(app: &mut App, ui: &mut egui::Ui) -> u8 {
    let is_touch = crate::ui::shell::is_touch_ui(ui.ctx());
    if is_touch && app.ui_state.ux.prefs_tab == 2 {
        app.ui_state.ux.prefs_tab = 0;
    }
    ui.horizontal_wrapped(|ui| {
        let tabs: &[(u8, &str)] = if is_touch {
            &[(0, "General"), (1, "Favorites")]
        } else {
            &[(0, "General"), (1, "Favorites"), (2, "Keyboard shortcuts")]
        };
        for &(i, label) in tabs {
            if ui.add(egui::Button::selectable(app.ui_state.ux.prefs_tab == i, tr(label))).clicked() {
                app.ui_state.ux.prefs_tab = i;
            }
        }
    });
    ui.separator();
    if app.ui_state.ux.prefs_tab != 2 {
        app.ui_state.ux.capture = None;
    }
    app.ui_state.ux.prefs_tab
}

fn add_suggested(app: &mut App) {
    for a in SUGGESTED {
        if !ux::is_favorite(&app.prefs.favorites, &a.id()) {
            app.prefs.favorites.push(a.id());
        }
    }
}

/// Favorites tab: reorder and remove.
pub fn favorites_editor(app: &mut App, ui: &mut egui::Ui, max_h: f32) {
    if !crate::ui::shell::is_touch_ui(ui.ctx()) {
        ui.label(RichText::new(tr("Quick commands on the Q key. Right-click any command to add it.")).weak());
    }
    let mut remove = None;
    let mut mv = None;
    let favs = app.prefs.favorites.clone();
    egui::ScrollArea::vertical().max_height(max_h - 60.0).auto_shrink([true, true]).show(ui, |ui| {
        egui::Grid::new("fav_list").num_columns(2).spacing([14.0, 6.0]).show(ui, |ui| {
            for (i, id) in favs.iter().enumerate() {
                match Act::from_id(id) {
                    Some(a) => ui.label(format!("{}  {}", a.icon(), tr(a.label()))),
                    None => ui.label(RichText::new(id).weak()),
                };
                ui.horizontal(|ui| {
                    if ui.small_button("⇧").on_hover_text(tr("Move up")).clicked() {
                        mv = Some((i, -1));
                    }
                    if ui.small_button("↓").on_hover_text(tr("Move down")).clicked() {
                        mv = Some((i, 1));
                    }
                    if ui.small_button("🗑").on_hover_text(tr("Remove from Favorites")).clicked() {
                        remove = Some(i);
                    }
                });
                ui.end_row();
            }
        });
    });
    if favs.is_empty() {
        ui.label(RichText::new(tr("No favorites yet.")).weak());
    }
    if let Some((i, d)) = mv {
        ux::move_favorite(&mut app.prefs.favorites, i, d);
    }
    if let Some(i) = remove {
        app.prefs.favorites.remove(i);
    }
    ui.horizontal(|ui| {
        if ui.button(tr("Add a few useful commands")).clicked() {
            add_suggested(app);
        }
        if ui.add_enabled(!favs.is_empty(), egui::Button::new(tr("Clear favorites"))).clicked() {
            app.prefs.favorites.clear();
        }
    });
}

/// Shortcuts tab: search, record a new key, restore.
pub fn shortcuts_editor(app: &mut App, ui: &mut egui::Ui, max_h: f32) {
    capture_step(app, ui.ctx());
    ui.horizontal(|ui| {
        ui.label("🔍");
        ui.add(egui::TextEdit::singleline(&mut app.ui_state.ux.shortcut_filter).hint_text(tr("Search commands…")).desired_width(200.0));
        if ui.add_enabled(!app.prefs.keymap.is_empty(), egui::Button::new(tr("Restore all"))).clicked() {
            app.prefs.keymap.restore_all();
            set_keymap(&app.prefs.keymap);
            app.ui_state.ux.capture = None;
        }
    });
    ui.label(RichText::new(tr("Click a shortcut, then press the new keys. Esc cancels.")).weak());
    let filter = app.ui_state.ux.shortcut_filter.to_lowercase();
    let mut start = None;
    let mut clear = None;
    let mut restore = None;
    let mut star = None;
    egui::ScrollArea::vertical().id_salt("shortcut_list").max_height((max_h - 150.0).max(100.0)).auto_shrink([true, true]).show(ui, |ui| {
        egui::Grid::new("shortcut_grid").num_columns(4).striped(true).show(ui, |ui| {
            for a in Act::all() {
                let label = tr(a.label());
                if !filter.is_empty() && !label.to_lowercase().contains(&filter) && !a.label().to_lowercase().contains(&filter) {
                    continue;
                }
                let id = a.id();
                let recording = app.ui_state.ux.capture.as_deref() == Some(id.as_str());
                ui.label(format!("{}  {label}", a.icon()));
                let text = if recording {
                    tr("Press the new keys…").to_string()
                } else {
                    match a.shortcut_text() {
                        s if s.is_empty() => tr("not set").to_string(),
                        s => s,
                    }
                };
                let changed = app.prefs.keymap.is_changed(&id);
                let mut rt = RichText::new(text).monospace();
                if changed {
                    rt = rt.color(tokens::of(ui).accent);
                }
                if ui.add(egui::Button::selectable(recording, rt).min_size(Vec2::new(130.0, 0.0))).clicked() {
                    start = Some(id.clone());
                }
                let fav = ux::is_favorite(&app.prefs.favorites, &id);
                if ui.selectable_label(fav, if fav { "★" } else { "☆" }).on_hover_text(tr(if fav { "Remove from Favorites" } else { "Add to Favorites" })).clicked() {
                    star = Some(id.clone());
                }
                ui.horizontal(|ui| {
                    if ui.add_enabled(changed, egui::Button::new("⟲")).on_hover_text(tr("Restore the default shortcut")).clicked() {
                        restore = Some(id.clone());
                    }
                    if ui.add_enabled(a.shortcut().is_some(), egui::Button::new("🗑")).on_hover_text(tr("Remove the shortcut")).clicked() {
                        clear = Some(id.clone());
                    }
                });
                ui.end_row();
            }
        });
    });
    if let Some(id) = start {
        app.ui_state.ux.capture = Some(id);
    }
    if let Some(id) = clear {
        app.prefs.keymap.clear(&id);
    }
    if let Some(id) = restore {
        app.prefs.keymap.restore(&id);
    }
    if let Some(id) = star {
        ux::toggle_favorite(&mut app.prefs.favorites, &id);
    }
    set_keymap(&app.prefs.keymap);
    ui.label(RichText::new(tr("Pie menus: hold Z (shading), ` (view) or Tab (mode); long-press on a touch screen.")).weak().small());
}

impl UxState {
    pub fn has_pie(&self) -> bool {
        self.pie.is_some()
    }
}


// ------------------------------------------------------------------ ruler and annotations

pub fn toggle_tool(app: &mut App, t: DrawTool) {
    let ux = &mut app.ui_state.ux;
    ux.tool = if ux.tool == t { DrawTool::None } else { t };
    ux.stroke = None;
    if ux.tool != DrawTool::Ruler {
        ux.ruler.clear();
    }
    app.sculpt_stroke = None;
    match app.ui_state.ux.tool {
        DrawTool::Ruler => app.toast(tr("Ruler: click 2 points to measure, a 3rd for the angle. Esc to leave.")),
        DrawTool::Annotate => app.toast(tr("Annotate: drag to draw. Esc to leave.")),
        DrawTool::None => {}
    }
}

pub fn clear_marks(app: &mut App) {
    app.ui_state.ux.ruler.clear();
    app.ui_state.ux.stroke = None;
    if !app.scene.annotations.is_empty() {
        app.label("Clear Annotations");
        app.scene.annotations.clear();
    }
}

/// Where the pointer touches the model, or else the plane through the view
/// target that faces the camera (so notes can be drawn in empty space).
fn point_under(app: &App, eye: &crate::camera::Eye, m: glam::Vec2) -> glam::Vec3 {
    let (ro, rd) = eye.ray(m);
    let mut best: Option<f32> = None;
    for o in app.scene.objects.iter().filter(|o| o.visible) {
        if let Some(mesh) = o.mesh() {
            let w = app.scene.world_matrix(o.id);
            let inv = w.inverse();
            let (lo, ld) = (inv.transform_point3(ro), inv.transform_vector3(rd));
            if let Some((t, _)) = mesh.raycast(lo, ld) {
                let p = w.transform_point3(lo + ld * t);
                let d = p.distance(ro);
                if best.is_none_or(|b| d < b) {
                    best = Some(d);
                }
            }
        }
    }
    let t = best.unwrap_or_else(|| {
        let n = eye.forward();
        let denom = rd.dot(n);
        if denom.abs() > 1e-6 { ((app.view.target - ro).dot(n) / denom).max(0.0) } else { app.view.dist }
    });
    ro + rd * t
}

/// Viewport input while the ruler or the pencil is on.
pub fn tool_input(app: &mut App, ctx: &egui::Context, resp: &egui::Response, eye: &crate::camera::Eye) {
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
        app.ui_state.ux.tool = DrawTool::None;
        app.ui_state.ux.ruler.clear();
        app.ui_state.ux.stroke = None;
        return;
    }
    // Middle drag still orbits.
    if resp.dragged_by(egui::PointerButton::Middle) {
        let d = resp.drag_delta();
        app.view.orbit(glam::Vec2::new(d.x, d.y));
    }
    let Some(p) = resp.interact_pointer_pos().or_else(|| ctx.pointer_latest_pos()) else { return };
    let m = glam::Vec2::new(p.x, p.y);
    match app.ui_state.ux.tool {
        DrawTool::Ruler => {
            if resp.clicked_by(egui::PointerButton::Primary) {
                let w = point_under(app, eye, m);
                let r = &mut app.ui_state.ux.ruler;
                if r.len() >= 3 {
                    r.clear();
                }
                r.push(w);
            }
            if resp.clicked_by(egui::PointerButton::Secondary) {
                app.ui_state.ux.ruler.pop();
            }
        }
        DrawTool::Annotate => {
            if resp.drag_started_by(egui::PointerButton::Primary) {
                app.ui_state.ux.stroke = Some(vec![point_under(app, eye, m)]);
            }
            let step = eye.units_per_px(app.view.target) * 3.0;
            if resp.dragged_by(egui::PointerButton::Primary) {
                let w = point_under(app, eye, m);
                if let Some(s) = app.ui_state.ux.stroke.as_mut() {
                    ux::push_stroke_point(s, w, step);
                }
            }
            if resp.drag_stopped_by(egui::PointerButton::Primary) {
                if let Some(s) = app.ui_state.ux.stroke.take().filter(|s| s.len() > 1) {
                    app.label("Annotate");
                    app.scene.annotations.push(s);
                }
            }
        }
        DrawTool::None => {}
    }
}

/// Everything the ruler and pencil show over the view, plus the statistics.
pub fn draw_marks(app: &App, painter: &egui::Painter, eye: &crate::camera::Eye, rect: Rect) {
    let to_pos = |p: glam::Vec3| eye.project(p).map(|s| Pos2::new(s.x, s.y));
    let pen = egui::Stroke::new(2.0, Color32::from_rgb(255, 215, 60));
    let strokes = app.scene.annotations.iter().chain(app.ui_state.ux.stroke.iter());
    for s in strokes {
        let pts: Vec<Pos2> = s.iter().filter_map(|p| to_pos(*p)).collect();
        if pts.len() > 1 {
            painter.add(egui::Shape::line(pts, pen));
        }
    }
    let r = &app.ui_state.ux.ruler;
    let ink = Color32::from_rgb(90, 220, 255);
    for w in r.windows(2) {
        if let (Some(a), Some(b)) = (to_pos(w[0]), to_pos(w[1])) {
            painter.line_segment([a, b], egui::Stroke::new(2.0, ink));
            let label = format!("{:.3} m", ux::ruler_distance(w[0], w[1]));
            let mid = a + (b - a) * 0.5;
            let galley = painter.layout_no_wrap(label, egui::FontId::proportional(14.0), Color32::WHITE);
            let box_rect = Rect::from_center_size(mid, galley.size() + Vec2::splat(8.0));
            painter.rect_filled(box_rect, 4.0, Color32::from_black_alpha(190));
            painter.galley(box_rect.min + Vec2::splat(4.0), galley, Color32::WHITE);
        }
    }
    for p in r {
        if let Some(s) = to_pos(*p) {
            painter.circle_filled(s, 4.0, ink);
        }
    }
    if let [a, b, c] = r[..] {
        if let (Some(deg), Some(sb)) = (ux::ruler_angle(a, b, c), to_pos(b)) {
            painter.text(sb + Vec2::new(8.0, -8.0), egui::Align2::LEFT_BOTTOM, format!("{deg:.1}°"), egui::FontId::proportional(14.0), Color32::from_rgb(255, 215, 60));
        }
    }
    if app.ui_state.ux.tool != DrawTool::None {
        let (icon, name) = if app.ui_state.ux.tool == DrawTool::Ruler { ("📏", "Ruler (Measure)") } else { ("✏", "Annotate (Draw)") };
        painter.text(rect.center_top() + Vec2::new(0.0, 8.0), egui::Align2::CENTER_TOP, format!("{icon} {} · Esc", tr(name)), egui::FontId::proportional(14.0), ink);
    }
    if app.prefs.overlays.stats {
        let (v, f, t) = app.scene.stats();
        let sel = app.selection.len();
        let txt = format!(
            "{} {} / {}\n{} {}\n{} {}\n{} {}",
            tr("Selected"), sel, app.scene.objects.len(),
            tr("Vertices"), v,
            tr("Faces"), f,
            tr("Triangles"), t
        );
        let galley = painter.layout(txt, egui::FontId::monospace(12.0), Color32::from_gray(225), 220.0);
        let at = Pos2::new(rect.min.x + 8.0, rect.max.y - galley.size().y - 18.0);
        painter.rect_filled(Rect::from_min_size(at, galley.size() + Vec2::splat(10.0)), 4.0, Color32::from_black_alpha(140));
        painter.galley(at + Vec2::splat(5.0), galley, Color32::from_gray(225));
    }
}
