//! Touch-native drill-down modal menu sheet for Mobile (`is_touch_ui`).
//! Replaces all desktop hover-cascading `ui.menu_button` submenus and clipping
//! popups with a single scrim-backed sheet strictly clamped inside `safe_rect`.
//! - 1 tap on any category drills in-place (`< Back` + title + `X`)
//! - 1 tap on any leaf action runs immediately and closes cleanly
//! - 1 tap outside on the dimmed scrim closes without leaking into the 3D viewport.

use crate::actions::Act;
use crate::app::{App, Mode};
use crate::paint_tool::PaintTarget;
use crate::render::Shading;
use crate::tr;
use crate::ui::icons::{self, Icon};
use crate::ui::mobile_deck::{self, MobileSide, MobileTask};
use crate::ui::mode_strip::{paint_brush_icon, sculpt_brush_icon, EDIT_MORE_ACTS};
use crate::ui::primitives::{
    hairline_sep, icon_button_r, menu_row, paint_top_edge_line, popup_frame, secondary_button,
    swatch_chip, toggle_row,
};
use crate::ui::scrub::elastic_scrub;
use crate::ui::shell;
use crate::ui::tokens::{self, radius, space, type_scale};
use crate::ui::top_bar::icon_for_act;
use atlas_core::constraints::{set_child_of_offset, Constraint};
use atlas_core::curve::CurvePreset;
use atlas_core::forces::FieldKind;
use atlas_core::fx_macro::FxCategory;
use atlas_core::joints::JointKind;
use atlas_core::modifiers::ModKind;
use atlas_core::paint::PaintBrush;
use atlas_core::particles::FxPreset;
use atlas_core::primitives::Primitive;
use atlas_core::scene::{LightKind, ObjId};
use atlas_core::sculpt::{Brush, Falloff};
use atlas_core::world::{TerrainPreset, WaterPreset};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Margin, Pos2, Rect, RichText, Sense, Vec2,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum MenuKind {
    Main,
    Add,
    AddModifier(ObjId),
    Mode,
    EditMore,
    Brushes,
    PaintColor,
    PaintSettings,
    Shading,
    Scene,
    MaterialPresets(ObjId),
    MaterialMore(ObjId),
    AddFx(FxCategory),
    AddConstraint(ObjId),
    TimelineMode,
    TimelineMore,
    PoseMore,
    WeightOps,
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct MobileMenuSheet {
    pub kind: Option<MenuKind>,
    pub subpage: Option<&'static str>,
}

fn sheet_id() -> egui::Id {
    egui::Id::unique("atlas_mobile_menu_state")
}

pub fn current(ctx: &egui::Context) -> MobileMenuSheet {
    ctx.data(|d| d.get_temp::<MobileMenuSheet>(sheet_id()))
        .unwrap_or_default()
}

pub fn is_open(ctx: &egui::Context, kind: MenuKind) -> bool {
    current(ctx).kind == Some(kind)
}

pub fn open(ctx: &egui::Context, kind: MenuKind) {
    ctx.data_mut(|d| {
        d.insert_temp(
            sheet_id(),
            MobileMenuSheet {
                kind: Some(kind),
                subpage: None,
            },
        );
    });
}

/// Opens a menu straight on one of its pages (e.g. the main menu's «Render»).
pub fn open_page(ctx: &egui::Context, kind: MenuKind, page: &'static str) {
    ctx.data_mut(|d| d.insert_temp(sheet_id(), MobileMenuSheet { kind: Some(kind), subpage: Some(page) }));
}

pub fn toggle(ctx: &egui::Context, kind: MenuKind) {
    let cur = current(ctx);
    if cur.kind == Some(kind) {
        close(ctx);
    } else {
        open(ctx, kind);
    }
}

pub fn close(ctx: &egui::Context) {
    ctx.data_mut(|d| d.insert_temp(sheet_id(), MobileMenuSheet::default()));
}

/// Full-width 44pt drill-down category row with icon + label + right chevron.
fn drill_row(ui: &mut egui::Ui, icon: Option<Icon>, label: &str) -> egui::Response {
    let t = tokens::of(ui);
    let h = space::ROW_TOUCH;
    let w = ui.available_width().max(160.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    let cr = CornerRadius::same(radius::CTRL);
    if resp.hovered() {
        ui.painter().rect_filled(rect, cr, t.bg_hover);
    }
    let fg = if resp.hovered() { t.ink_primary } else { t.ink_secondary };
    let ic_col = if resp.hovered() { t.ink_primary } else { t.ink_muted };
    if let Some(ic) = icon {
        let ic_rect = Rect::from_center_size(
            Pos2::new(rect.left() + space::SM + 8.0, rect.center().y),
            Vec2::splat(15.0),
        );
        icons::paint(ui.painter(), ic_rect, ic, ic_col);
    }
    let text_x = rect.left() + space::SM + 16.0 + space::SM;
    let chev_x = rect.right() - space::SM - 8.0;
    let clip = ui.painter().with_clip_rect(Rect::from_min_max(
        Pos2::new(text_x, rect.top()),
        Pos2::new((chev_x - 10.0).max(text_x + 16.0), rect.bottom()),
    ));
    clip.text(
        Pos2::new(text_x, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(type_scale::BODY),
        fg,
    );
    let chev_rect = Rect::from_center_size(Pos2::new(chev_x, rect.center().y), Vec2::splat(13.0));
    icons::paint(ui.painter(), chev_rect, Icon::ChevronRight, t.ink_muted);
    resp
}

/// Leaf action row: executes `a` immediately on tap and returns `true` to close the sheet.
fn leaf_act(ui: &mut egui::Ui, app: &mut App, a: Act) -> bool {
    let en = a.enabled(app);
    let active = crate::ux::act_active(app, a);
    let resp = menu_row(ui, icon_for_act(a), tr(a.label()), "", active, en);
    if en && resp.clicked() {
        a.run(app, ui.ctx());
        return true;
    }
    false
}

fn leaf_acts(ui: &mut egui::Ui, app: &mut App, acts: &[Act]) -> bool {
    let mut ran = false;
    for &a in acts {
        if leaf_act(ui, app, a) {
            ran = true;
        }
    }
    ran
}

fn section_label(ui: &mut egui::Ui, label: &str) {
    let t = tokens::of(ui);
    ui.add_space(space::XS);
    ui.label(
        RichText::new(label)
            .size(type_scale::META)
            .color(t.ink_muted),
    );
}

fn sheet_title(kind: MenuKind, subpage: Option<&'static str>) -> &'static str {
    if let Some(sub) = subpage {
        return sub;
    }
    match kind {
        MenuKind::Main => "Menu",
        MenuKind::Add => "Add",
        MenuKind::AddModifier(_) => "Add Modifier",
        MenuKind::Mode => "Modes",
        MenuKind::EditMore => "More",
        MenuKind::Brushes => "Brushes",
        MenuKind::PaintColor => "Brush color",
        MenuKind::PaintSettings => "Paint",
        MenuKind::Shading => "Shading",
        MenuKind::Scene => "Scene",
        MenuKind::MaterialPresets(_) => "Preset",
        MenuKind::MaterialMore(_) => "Material",
        MenuKind::AddFx(_) => "FX Catalog",
        MenuKind::AddConstraint(_) => "Add Constraint...",
        MenuKind::TimelineMode => "Timeline",
        MenuKind::TimelineMore => "Playback",
        MenuKind::PoseMore => "Pose",
        MenuKind::WeightOps => "Weights",
    }
}

fn back_target(kind: MenuKind, subpage: &'static str) -> Option<&'static str> {
    if kind == MenuKind::Main && matches!(subpage, "Export" | "Open Recent") {
        return Some("File");
    }
    None
}

/// Render the active mobile drill-down modal menu sheet (if any) clamped strictly inside `safe_rect`.
pub fn show(
    app: &mut App,
    ctx: &egui::Context,
    side: &mut Option<MobileSide>,
    timeline_open: &mut bool,
) {
    let mut state = current(ctx);
    let Some(kind) = state.kind else { return };

    let t = tokens::ctx(ctx);
    let sr = shell::safe_rect(ctx);
    // The main menu drops down under the ☰ button as one list with
    // sections, like the Godot ATLAS; its pages keep the drill-down sheet.
    let godot = kind == MenuKind::Main && state.subpage.is_none();
    let (sheet_w, max_sheet_h, body_max_h, x, y) = if godot {
        let w = (sr.width() * 0.5).clamp(280.0, 420.0);
        let y = sr.top() + space::ROW_TOUCH + 16.0;
        let h = (sr.bottom() - y - 8.0).max(160.0);
        (w, h, h - 20.0, sr.right() - w - 8.0, y)
    } else {
        let w = (sr.width() - 24.0).clamp(220.0, 380.0);
        let h = (sr.height() * 0.72).clamp(200.0, 560.0);
        (w, h, (h - space::ROW_TOUCH - 32.0).max(120.0), sr.center().x - w * 0.5, (sr.top() + (sr.height() - h) * 0.35).max(sr.top() + 8.0))
    };

    let mut close_now = false;
    let modal = egui::Modal::new(egui::Id::unique("atlas_mobile_menu_modal"))
        .area(
            egui::Area::new(egui::Id::unique("atlas_mobile_menu_area"))
                .fixed_pos(Pos2::new(x, y))
                .constrain_to(sr.shrink(4.0))
                .order(egui::Order::Foreground),
        )
        .frame(popup_frame(&t, radius::CAPSULE, Margin::same(10)))
        .backdrop_color(Color32::from_black_alpha(if godot { 0 } else if t.dark { 118 } else { 76 }))
        .show(ctx, |ui| {
            ui.set_width((sheet_w - 20.0).max(180.0));
            ui.set_max_height(max_sheet_h);
            ui.spacing_mut().interact_size.y = space::ROW_TOUCH;
            ui.spacing_mut().item_spacing.y = space::XS;

            // Header bar (44pt): optional [< Back] + Title + [X]
            if !godot {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = space::XS;
                if let Some(sub) = state.subpage {
                    if icon_button_r(
                        ui,
                        Some(Icon::ChevronLeft),
                        tr("Back"),
                        false,
                        Vec2::new(72.0, space::ROW_TOUCH),
                        radius::CAPSULE_IN,
                    )
                    .clicked()
                    {
                        state.subpage = back_target(kind, sub);
                    }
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
                        close_now = true;
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(tr(sheet_title(kind, state.subpage)))
                                    .font(tokens::font_semibold(type_scale::TITLE))
                                    .color(t.ink_primary),
                            )
                            .truncate(),
                        );
                    });
                });
            });

            hairline_sep(ui);
            }

            egui::ScrollArea::vertical()
                .id_salt(("atlas_mobile_menu_scroll", kind, state.subpage))
                .max_height(body_max_h)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().interact_size.y = space::ROW_TOUCH;
                    ui.spacing_mut().item_spacing.y = space::XS;
                    if render_body(app, ui, kind, &mut state.subpage, side, timeline_open) {
                        close_now = true;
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

    if close_now || modal.should_close() {
        close(ctx);
    } else {
        ctx.data_mut(|d| d.insert_temp(sheet_id(), state));
    }
}

fn render_body(
    app: &mut App,
    ui: &mut egui::Ui,
    kind: MenuKind,
    subpage: &mut Option<&'static str>,
    side: &mut Option<MobileSide>,
    timeline_open: &mut bool,
) -> bool {
    match kind {
        MenuKind::Main => body_main(app, ui, subpage, side, timeline_open),
        MenuKind::Add => body_add(app, ui, subpage),
        MenuKind::AddModifier(id) => body_add_modifier(app, ui, id, subpage),
        MenuKind::Mode => body_mode(app, ui, side, timeline_open),
        MenuKind::EditMore => {
            let mut close = leaf_acts(ui, app, &[Act::LoopCut, Act::Knife, Act::Subdivide]);
            hairline_sep(ui);
            close |= leaf_acts(ui, app, EDIT_MORE_ACTS);
            close
        }
        MenuKind::Brushes => body_brushes(app, ui),
        MenuKind::PaintColor => body_paint_color(app, ui),
        MenuKind::PaintSettings => body_paint_settings(app, ui),
        MenuKind::Shading => body_shading(app, ui),
        MenuKind::Scene => {
            crate::ui::top_bar::scene_bundle_popup(app, ui);
            false
        }
        MenuKind::MaterialPresets(id) => body_material_presets(app, ui, id),
        MenuKind::MaterialMore(id) => body_material_more(app, ui, id),
        MenuKind::AddFx(default_tab) => body_add_fx(app, ui, default_tab),
        MenuKind::AddConstraint(id) => body_add_constraint(app, ui, id),
        MenuKind::TimelineMode => body_timeline_mode(app, ui),
        MenuKind::PoseMore => body_pose_more(app, ui),
        MenuKind::WeightOps => body_weight_ops(app, ui),
        MenuKind::TimelineMore => {
            let mut close_tl = false;
            crate::ui::timeline::playback_overflow_popup(app, ui, true, Some(&mut close_tl));
            if close_tl {
                *timeline_open = false;
                return true;
            }
            false
        }
    }
}

fn body_main(
    app: &mut App,
    ui: &mut egui::Ui,
    subpage: &mut Option<&'static str>,
    side: &mut Option<MobileSide>,
    timeline_open: &mut bool,
) -> bool {
    match *subpage {
        None => crate::ui::godot_shell::main_menu_list(app, ui, subpage, side, timeline_open),
        Some("All Commands") => {
            if menu_row(ui, Some(Icon::Sheet), tr("Scene Objects"), "", false, true).clicked() {
                *side = Some(MobileSide::Objects);
                *timeline_open = false;
                return true;
            }
            if leaf_acts(ui, app, &[Act::Search, Act::Home, Act::Save, Act::RenderImage]) {
                return true;
            }
            hairline_sep(ui);
            if drill_row(ui, Some(Icon::Folder), tr("File")).clicked() {
                *subpage = Some("File");
            }
            if drill_row(ui, Some(Icon::Render), tr("Render")).clicked() {
                *subpage = Some("Render");
            }
            if drill_row(ui, Some(Icon::Eye), tr("View")).clicked() {
                *subpage = Some("View");
            }
            if drill_row(ui, Some(Icon::Mesh), tr("Workspace")).clicked() {
                *subpage = Some("Workspace");
            }
            if drill_row(ui, Some(Icon::Edit), tr("Modes")).clicked() {
                *subpage = Some("Modes");
            }
            if drill_row(ui, Some(Icon::Material), tr("Look")).clicked() {
                *subpage = Some("Look");
            }
            if drill_row(ui, Some(Icon::Nodes), tr("Scripting")).clicked() {
                *subpage = Some("Scripting");
            }
            hairline_sep(ui);
            if leaf_acts(ui, app, &[Act::PieMain, Act::Favorites]) {
                return true;
            }
            hairline_sep(ui);
            leaf_acts(
                ui,
                app,
                &[Act::Preferences, Act::Help, Act::About, Act::ReportBug],
            )
        }
        Some("File") => {
            if drill_row(ui, Some(Icon::Save), tr("Export")).clicked() {
                *subpage = Some("Export");
            }
            if !app.prefs.recent.is_empty()
                && drill_row(ui, Some(Icon::Folder), tr("Open Recent")).clicked()
            {
                *subpage = Some("Open Recent");
            }
            hairline_sep(ui);
            leaf_acts(
                ui,
                app,
                &[
                    Act::Home,
                    Act::New,
                    Act::Open,
                    Act::Save,
                    Act::SaveAs,
                    Act::SaveVersion,
                    Act::Import,
                    Act::ImportPcf,
                    Act::Versions,
                    Act::Library,
                    Act::SaveToLibrary,
                    Act::Downloads,
                    Act::Sketchfab,
                    Act::Sfmlab,
                    Act::ExportBackup,
                    Act::BatchBackup,
                    Act::ImportBackup,
                    Act::ImportUnity,
                ],
            )
        }
        Some("Export") => leaf_acts(
            ui,
            app,
            &[
                Act::ExportGlb,
                Act::ExportObj,
                Act::ExportStl,
                Act::ExportFbx,
                Act::ExportUsd,
                Act::ExportUsdz,
                Act::ExportPly,
            ],
        ),
        Some("Open Recent") => {
            for r in app.prefs.recent.clone() {
                if menu_row(ui, Some(Icon::Folder), &r, "", false, true).clicked() {
                    let p = std::path::PathBuf::from(&r);
                    if app.is_dirty() {
                        app.ui_state.confirm = Some(crate::app::Confirm::OpenPath(p));
                    } else {
                        app.load_path(p);
                    }
                    return true;
                }
            }
            false
        }
        Some("Render") => leaf_acts(
            ui,
            app,
            &[
                Act::RenderImage,
                Act::RenderTransparentPng,
                Act::RenderTurntable,
                Act::RenderAnimation,
                Act::RenderGif,
                Act::RenderMp4,
                Act::RenderWebm,
                Act::RenderQueue,
                Act::BakeTextures,
            ],
        ),
        Some("View") => {
            if leaf_acts(
                ui,
                app,
                &[
                    Act::FrameSelected,
                    Act::FrameAll,
                    Act::ToggleOrtho,
                    Act::ViewCamera,
                    Act::AlignCameraToView,
                    Act::IsolateToggle,
                ],
            ) {
                return true;
            }
            toggle_row(ui, tr("Grid"), &mut app.show_grid);
            toggle_row(ui, tr("X-Ray"), &mut app.xray);
            hairline_sep(ui);
            leaf_acts(
                ui,
                app,
                &[
                    Act::PieShading,
                    Act::CleanView,
                    Act::ShowAllPanels,
                    Act::ToggleTimeline,
                    Act::ToggleStats,
                    Act::ToggleFaceOrientation,
                    Act::ToggleWireOnTop,
                    Act::CycleMatcap,
                    Act::ToolRuler,
                    Act::ToolAnnotate,
                    Act::ClearAnnotations,
                ],
            )
        }
        Some("Workspace") => {
            for ws in atlas_core::ux::Workspace::ALL {
                let ic = match ws {
                    atlas_core::ux::Workspace::Layout => Icon::Mesh,
                    atlas_core::ux::Workspace::Modeling => Icon::Edit,
                    atlas_core::ux::Workspace::Sculpting => Icon::BrushDraw,
                    atlas_core::ux::Workspace::Animation => Icon::Timeline,
                    atlas_core::ux::Workspace::Render => Icon::Render,
                };
                if menu_row(ui, Some(ic), tr(ws.name()), "", app.prefs.workspace == ws, true)
                    .clicked()
                {
                    crate::ux::apply_workspace(app, ws);
                    return true;
                }
            }
            false
        }
        Some("Modes") => leaf_acts(
            ui,
            app,
            &[
                Act::ObjectMode,
                Act::ToggleEdit,
                Act::ToggleSculpt,
                Act::TogglePaintTexture,
                Act::TogglePaintVertex,
                Act::TogglePose,
            ],
        ),
        Some("Look") => {
            let mut en = app.scene.look.enabled;
            if toggle_row(ui, tr("Effects on"), &mut en).changed() {
                Act::ToggleLook.run(app, ui.ctx());
            }
            if crate::ui_look::looks_grid(app, ui) {
                return true;
            }
            hairline_sep(ui);
            leaf_acts(ui, app, &[Act::SaveLook, Act::LookSettings])
        }
        Some("Scripting") => {
            if leaf_acts(ui, app, &[Act::ScriptEditor, Act::ScriptConsole, Act::RunScript]) {
                return true;
            }
            hairline_sep(ui);
            let on = crate::ui_script::enabled_addons(app);
            if on.is_empty() {
                ui.label(
                    RichText::new(tr("No add-ons enabled"))
                        .size(type_scale::META)
                        .color(tokens::of(ui).ink_muted),
                );
            }
            for i in on {
                let name = app.script.addons[i].name.clone();
                if menu_row(ui, Some(Icon::Nodes), &name, "", false, true).clicked() {
                    crate::ui_script::run_addon(app, i);
                    return true;
                }
            }
            hairline_sep(ui);
            leaf_acts(ui, app, &[Act::Addons, Act::ReloadAddons])
        }
        _ => {
            *subpage = None;
            false
        }
    }
}

fn body_add(app: &mut App, ui: &mut egui::Ui, subpage: &mut Option<&'static str>) -> bool {
    if app.mode == Mode::Edit && app.active_object().is_some_and(|o| o.armature().is_some()) {
        section_label(ui, tr("Bone"));
        return leaf_acts(ui, app, &[Act::AddBone, Act::ExtrudeBone, Act::ParentBone]);
    }

    let before = app.scene.objects.len();
    let ran = match *subpage {
        None => {
            // Import first: two taps from the editor (+ → Import model),
            // as in the Godot ATLAS.
            if app.mode == Mode::Object {
                section_label(ui, tr("Import"));
                if leaf_acts(ui, app, &[Act::Import, Act::Library, Act::Downloads, Act::Sketchfab, Act::Sfmlab]) {
                    return true;
                }
                hairline_sep(ui);
            }
            let mut did = false;
            section_label(ui, tr("Mesh"));
            for p in Primitive::ALL {
                if leaf_act(ui, app, Act::AddPrim(p)) {
                    did = true;
                }
            }
            if !did && app.mode == Mode::Object {
                hairline_sep(ui);
                if drill_row(ui, Some(Icon::Curve), tr("Curve")).clicked() {
                    *subpage = Some("Curve");
                }
                if drill_row(ui, Some(Icon::World), tr("Water")).clicked() {
                    *subpage = Some("Water");
                }
                if drill_row(ui, Some(Icon::World), tr("Terrain")).clicked() {
                    *subpage = Some("Terrain");
                }
                if drill_row(ui, Some(Icon::Light), tr("Light")).clicked() {
                    *subpage = Some("Light");
                }
                if drill_row(ui, Some(Icon::Emitter), tr("Effect")).clicked() {
                    *subpage = Some("Effect");
                }
                if drill_row(ui, Some(Icon::Constraints), tr("Physics")).clicked() {
                    *subpage = Some("Physics");
                }
                hairline_sep(ui);
                did |= leaf_acts(
                    ui,
                    app,
                    &[
                        Act::AddText,
                        Act::AddCamera,
                        Act::AddEmpty,
                        Act::AddArmature,
                        Act::AddHumanRig,
                        Act::AddAnimalRig,
                        Act::AddLattice,
                        Act::AddMetaball,
                        Act::AddPencil,
                        Act::New2DAnimation,
                        Act::AddVideoPlane,
                        Act::AddInstance,
                    ],
                );
            }
            did
        }
        Some("Curve") => {
            let mut did = false;
            for p in CurvePreset::ALL {
                did |= leaf_act(ui, app, Act::AddCurve(p));
            }
            did
        }
        Some("Water") => {
            let mut did = false;
            for p in WaterPreset::ALL {
                did |= leaf_act(ui, app, Act::AddWater(p));
            }
            did
        }
        Some("Terrain") => {
            let mut did = false;
            for p in TerrainPreset::ALL {
                did |= leaf_act(ui, app, Act::AddTerrain(p));
            }
            did
        }
        Some("Light") => leaf_acts(
            ui,
            app,
            &[
                Act::AddLight(LightKind::Point),
                Act::AddLight(LightKind::Sun),
                Act::AddLight(LightKind::Spot),
            ],
        ),
        Some("Effect") => {
            let mut did = false;
            for p in FxPreset::MENU {
                did |= leaf_act(ui, app, Act::AddEffect(p));
            }
            did
        }
        Some("Physics") => {
            let mut did = false;
            section_label(ui, tr("Joint"));
            for k in JointKind::ALL {
                did |= leaf_act(ui, app, Act::AddJoint(k));
            }
            hairline_sep(ui);
            section_label(ui, tr("Force Field"));
            for k in FieldKind::ALL {
                did |= leaf_act(ui, app, Act::AddForceField(k));
            }
            did
        }
        _ => {
            *subpage = None;
            false
        }
    };
    if ran {
        mobile_deck::start_placing(app, before);
    }
    ran
}

fn body_add_modifier(
    app: &mut App,
    ui: &mut egui::Ui,
    _id: ObjId,
    subpage: &mut Option<&'static str>,
) -> bool {
    const GENERATE: &[&str] = &[
        "Subdivision Surface",
        "Mirror",
        "Array",
        "Solidify",
        "Screw",
        "Wireframe",
        "Skin",
        "Bevel",
        "Triangulate",
        "Boolean",
        "Decimate",
        "Weld",
    ];
    const DEFORM: &[&str] = &[
        "Smooth",
        "Displace",
        "Wave",
        "Twist",
        "Bend",
        "Taper",
        "Lattice",
        "Shrinkwrap",
        "Hook",
        "Cast",
        "Curve",
    ];

    match *subpage {
        None => {
            if drill_row(ui, Some(Icon::Modifiers), tr("Generate")).clicked() {
                *subpage = Some("Generate");
            }
            if drill_row(ui, Some(Icon::Sliders), tr("Deform")).clicked() {
                *subpage = Some("Deform");
            }
            false
        }
        Some(group) => {
            let list = if group == "Deform" { DEFORM } else { GENERATE };
            for name in list {
                let Some(index) = ModKind::TEMPLATES.iter().position(|tpl| tpl.0 == *name) else {
                    continue;
                };
                if menu_row(ui, Some(Icon::Modifiers), tr(name), "", false, true).clicked() {
                    Act::AddModifier(index).run(app, ui.ctx());
                    return true;
                }
            }
            false
        }
    }
}

fn body_mode(
    app: &mut App,
    ui: &mut egui::Ui,
    side: &mut Option<MobileSide>,
    timeline_open: &mut bool,
) -> bool {
    let look_mode = mobile_deck::get_look_mode(ui.ctx());
    let cur_task = MobileTask::current(app, *timeline_open, look_mode);
    let has_mesh = app.active_object().is_some_and(|o| o.mesh().is_some());
    let has_arm = app.active_armature_id().is_some();
    for (task, enabled) in [
        (MobileTask::Object, true),
        (MobileTask::Edit, has_mesh || has_arm || app.mode == Mode::Edit),
        (MobileTask::Sculpt, has_mesh || app.mode == Mode::Sculpt),
        (MobileTask::Paint, has_mesh || app.mode == Mode::Paint),
        (MobileTask::Pose, has_arm || app.mode == Mode::Pose),
        (MobileTask::Draw, app.active_pencil().is_some() || app.mode == Mode::Draw),
        (MobileTask::Animate, true),
        (MobileTask::Look, true),
    ] {
        if menu_row(
            ui,
            Some(task.icon()),
            tr(task.label()),
            "",
            cur_task == task,
            enabled,
        )
        .clicked()
            && enabled
        {
            mobile_deck::switch_mobile_task(app, ui.ctx(), task, timeline_open, side);
            return true;
        }
    }
    false
}

fn body_brushes(app: &mut App, ui: &mut egui::Ui) -> bool {
    section_label(ui, tr("Brushes"));
    for b in Brush::ALL {
        if menu_row(
            ui,
            Some(sculpt_brush_icon(b)),
            tr(b.name()),
            "",
            app.sculpt.brush == b,
            true,
        )
        .clicked()
        {
            crate::sculpt_tool::brush_action(b).run(app, ui.ctx());
            return true;
        }
    }
    hairline_sep(ui);
    section_label(ui, tr("Sculpt Settings"));
    elastic_scrub(
        ui,
        "mob_sculpt_radius",
        tr("Radius"),
        &mut app.sculpt.radius,
        0.05,
        5.0,
        0.05,
        " m",
        false,
    );
    elastic_scrub(
        ui,
        "mob_sculpt_strength",
        tr("Strength"),
        &mut app.sculpt.strength,
        0.0,
        1.0,
        0.02,
        "",
        false,
    );
    toggle_row(ui, tr("Carve"), &mut app.sculpt.invert);
    toggle_row(ui, tr("Mirror X"), &mut app.sculpt.mirror_x);
    toggle_row(ui, tr("Mirror Y"), &mut app.sculpt.mirror_y);
    toggle_row(ui, tr("Mirror Z"), &mut app.sculpt.mirror_z);
    toggle_row(ui, tr("Show mask"), &mut app.sculpt.show_mask);

    section_label(ui, tr("Falloff"));
    let falloffs = [
        (Falloff::Smooth, "Smooth"),
        (Falloff::Linear, "Linear"),
        (Falloff::Sharp, "Sharp"),
        (Falloff::Constant, "Constant"),
    ];
    let labels: Vec<&str> = falloffs.iter().map(|(_, n)| tr(n)).collect();
    let mut f_idx = falloffs
        .iter()
        .position(|(f, _)| *f == app.sculpt.falloff)
        .unwrap_or(0);
    if crate::ui::primitives::proportional_segmented_bar(
        ui,
        "mob_sculpt_falloff",
        &labels,
        &mut f_idx,
        ui.available_width(),
        space::ROW_TOUCH,
    ) {
        app.sculpt.falloff = falloffs[f_idx].0;
    }

    hairline_sep(ui);
    elastic_scrub(
        ui,
        "mob_sculpt_voxel",
        tr("Voxel size"),
        &mut app.sculpt.voxel,
        0.02,
        1.0,
        0.01,
        " m",
        false,
    );
    let full = Vec2::new(ui.available_width().max(140.0), space::ROW_TOUCH);
    for a in [
        Act::SculptRemesh,
        Act::SculptDynamic,
        Act::MultiresAdd,
        Act::MultiresLower,
        Act::MultiresHigher,
    ] {
        let en = a.enabled(app);
        let r = ui.add_enabled_ui(en, |ui| secondary_button(ui, None, tr(a.label()), full));
        if en && r.inner.clicked() {
            a.run(app, ui.ctx());
            return true;
        }
    }
    hairline_sep(ui);
    leaf_acts(ui, app, &[Act::MaskClear, Act::MaskInvert, Act::MaskSmooth])
}

fn body_paint_color(app: &mut App, ui: &mut egui::Ui) -> bool {
    let mut c32 = Color32::from_rgba_unmultiplied(
        (app.paint.color[0].clamp(0.0, 1.0) * 255.0).round() as u8,
        (app.paint.color[1].clamp(0.0, 1.0) * 255.0).round() as u8,
        (app.paint.color[2].clamp(0.0, 1.0) * 255.0).round() as u8,
        (app.paint.color[3].clamp(0.0, 1.0) * 255.0).round() as u8,
    );
    if egui::color_picker::color_picker_color32(
        ui,
        &mut c32,
        egui::color_picker::Alpha::OnlyBlend,
    ) {
        app.paint.color = [
            f32::from(c32.r()) / 255.0,
            f32::from(c32.g()) / 255.0,
            f32::from(c32.b()) / 255.0,
            f32::from(c32.a()) / 255.0,
        ];
    }
    false
}

fn body_paint_settings(app: &mut App, ui: &mut egui::Ui) -> bool {
    if menu_row(
        ui,
        Some(Icon::Material),
        tr("Texture"),
        "",
        app.paint.target == PaintTarget::Texture,
        true,
    )
    .clicked()
    {
        crate::paint_tool::flush(app);
        app.paint.target = PaintTarget::Texture;
        app.paint.stroke = None;
        app.shading = Shading::Material;
        return true;
    }
    if menu_row(
        ui,
        Some(Icon::Mesh),
        tr("Vertex Colors"),
        "",
        app.paint.target == PaintTarget::Vertex,
        true,
    )
    .clicked()
    {
        crate::paint_tool::flush(app);
        app.paint.target = PaintTarget::Vertex;
        app.paint.stroke = None;
        return true;
    }
    hairline_sep(ui);
    for b in PaintBrush::ALL {
        if menu_row(
            ui,
            Some(paint_brush_icon(b)),
            tr(b.name()),
            "",
            app.paint.brush == b,
            true,
        )
        .clicked()
        {
            app.paint.brush = b;
            return true;
        }
    }
    if app.paint.brush == PaintBrush::Clone {
        toggle_row(ui, tr("Set clone source"), &mut app.paint.picking_source);
    }
    hairline_sep(ui);
    elastic_scrub(
        ui,
        "mob_paint_size",
        tr("Size"),
        &mut app.paint.size,
        3.0,
        200.0,
        1.0,
        " px",
        false,
    );
    elastic_scrub(
        ui,
        "mob_paint_strength",
        tr("Strength"),
        &mut app.paint.strength,
        0.0,
        1.0,
        0.02,
        "",
        false,
    );
    elastic_scrub(
        ui,
        "mob_paint_hardness",
        tr("Hardness"),
        &mut app.paint.hardness,
        0.0,
        1.0,
        0.02,
        "",
        false,
    );
    toggle_row(ui, tr("Mirror X"), &mut app.paint.mirror_x);
    toggle_row(ui, tr("Pen pressure"), &mut app.paint.use_pressure);
    hairline_sep(ui);
    if app.paint.target == PaintTarget::Texture {
        leaf_acts(ui, app, &[Act::PaintNewTexture, Act::PaintExportPng, Act::UvEditor])
    } else {
        leaf_acts(ui, app, &[Act::PaintFillAll, Act::PaintClearColors])
    }
}

fn body_shading(app: &mut App, ui: &mut egui::Ui) -> bool {
    for (mode, icon, label) in [
        (Shading::Wireframe, Icon::Wireframe, "Wireframe"),
        (Shading::Solid, Icon::Mesh, "Solid"),
        (Shading::Material, Icon::Material, "Material Preview"),
    ] {
        if menu_row(ui, Some(icon), tr(label), "", app.shading == mode, true).clicked() {
            app.shading = mode;
            return true;
        }
    }
    hairline_sep(ui);
    toggle_row(ui, tr("X-Ray"), &mut app.xray);
    toggle_row(ui, tr("Grid"), &mut app.show_grid);
    hairline_sep(ui);
    leaf_act(ui, app, Act::PieShading)
}

fn body_material_presets(app: &mut App, ui: &mut egui::Ui, id: ObjId) -> bool {
    let slot = app.ui_state.active_mat_slot as u16;
    let Some(mut m) = app.scene.get(id).map(|o| o.material_at(slot).clone()) else {
        return true;
    };
    let w = ui.available_width().max(160.0);
    for &(name, c, metal, rough, emit) in &crate::panels::MATERIAL_PRESETS {
        let is_match = (m.base_color[0] - c[0]).abs() < 0.02
            && (m.base_color[1] - c[1]).abs() < 0.02
            && (m.base_color[2] - c[2]).abs() < 0.02
            && (m.metallic - metal).abs() < 0.02
            && (m.roughness - rough).abs() < 0.02
            && (m.emission - emit).abs() < 0.05;
        let col = Color32::from_rgb(
            (c[0].powf(1.0 / 2.2) * 255.0) as u8,
            (c[1].powf(1.0 / 2.2) * 255.0) as u8,
            (c[2].powf(1.0 / 2.2) * 255.0) as u8,
        );
        if swatch_chip(ui, tr(name), col, is_match, Some(w)).clicked() {
            m.base_color = c;
            m.metallic = metal;
            m.roughness = rough;
            m.emission = emit;
            if let Some(o) = app.scene.get_mut(id) {
                if let Some(dst) = o.material_at_mut(slot) {
                    *dst = m;
                }
            }
            if slot == 0 {
                app.sync_object_surface_fx(id);
            }
            app.label("Material");
            return true;
        }
    }
    false
}

fn body_material_more(app: &mut App, ui: &mut egui::Ui, id: ObjId) -> bool {
    if menu_row(ui, Some(Icon::Material), tr("Material Editor"), "", false, true).clicked() {
        Act::MaterialEditor.run(app, ui.ctx());
        return true;
    }
    if menu_row(ui, Some(Icon::Nodes), tr("Node Editor"), "", false, true).clicked() {
        Act::NodeEditor.run(app, ui.ctx());
        return true;
    }
    if app.shading != Shading::Material
        && menu_row(ui, Some(Icon::Material), tr("Material Preview"), "", false, true).clicked()
    {
        app.shading = Shading::Material;
        return true;
    }
    if app.selection.len() > 1
        && menu_row(ui, Some(Icon::Duplicate), tr("Copy material to selected"), "", false, true)
            .clicked()
    {
        if let Some(m) = app.scene.get(id).map(|o| o.material.clone()) {
            for s in app.selection.clone() {
                if let Some(target_obj) = app.scene.get_mut(s) {
                    target_obj.material = m.clone();
                }
            }
            app.label("Copy Material");
        }
        return true;
    }
    false
}

fn body_add_fx(app: &mut App, ui: &mut egui::Ui, default_tab: FxCategory) -> bool {
    use crate::ui::fx_rack::{
        catalog_picker_ui, handle_catalog_action, maker_source_for_category, CatalogTab,
    };
    app.fx_ui.ensure_user_fx();
    let tab_id = egui::Id::unique("atlas_mobile_fx_tab_v2");
    let mut tab = ui
        .ctx()
        .data(|d| d.get_temp::<CatalogTab>(tab_id))
        .unwrap_or(CatalogTab::Category(default_tab));
    let act = catalog_picker_ui(ui, &mut tab, &mut app.fx_ui.search, &app.fx_ui.user_fx);
    ui.ctx().data_mut(|d| d.insert_temp(tab_id, tab));
    let default_src = match tab {
        CatalogTab::Category(c) => maker_source_for_category(c),
        CatalogTab::MyEffects => maker_source_for_category(default_tab),
    };
    handle_catalog_action(app, act, default_src)
}

fn body_add_constraint(app: &mut App, ui: &mut egui::Ui, id: ObjId) -> bool {
    for (type_id, name) in [
        ("copy_location", "Copy Location"),
        ("copy_rotation", "Copy Rotation"),
        ("copy_scale", "Copy Scale"),
        ("track_to", "Track To"),
        ("damped_track", "Damped Track"),
        ("child_of", "Child Of"),
        ("limit_location", "Limit Location"),
        ("limit_rotation", "Limit Rotation"),
        ("limit_scale", "Limit Scale"),
        ("keep_volume", "Keep Volume"),
    ] {
        if menu_row(ui, Some(Icon::Constraints), tr(name), "", false, true).clicked() {
            let mut c = Constraint::default_for(type_id);
            if c.kind.has_target() {
                for &sel_id in &app.selection {
                    if !atlas_core::constraints::would_loop(&app.scene, id, sel_id) {
                        c.kind.set_target(Some(sel_id));
                        if type_id == "child_of" {
                            if let (Some(o), Some(target_obj)) =
                                (app.scene.get(id), app.scene.get(sel_id))
                            {
                                set_child_of_offset(&mut c, o, target_obj);
                            }
                        }
                        break;
                    }
                }
            }
            if let Some(o) = app.scene.get_mut(id) {
                o.constraints.push(c);
            }
            app.scene.apply_constraints_and_drivers(app.frame);
            app.label("Constraint");
            return true;
        }
    }
    false
}

fn body_timeline_mode(app: &mut App, ui: &mut egui::Ui) -> bool {
    let cur_idx = crate::ui::timeline::active_view_idx(app);
    for (i, (ic, lbl)) in [
        (Icon::Timeline, "Timeline"),
        (Icon::Grid, "Dope Sheet"),
        (Icon::Curve, "Curves"),
        (Icon::Sheet, "NLA"),
    ]
    .into_iter()
    .enumerate()
    {
        if menu_row(ui, Some(ic), tr(lbl), "", cur_idx == i, true).clicked() {
            crate::ui::timeline::set_view_idx(app, i);
            return true;
        }
    }
    false
}

fn body_pose_more(app: &mut App, ui: &mut egui::Ui) -> bool {
    section_label(ui, tr("Pose"));
    let mut ran = leaf_acts(
        ui,
        app,
        &[
            Act::CopyPose,
            Act::PastePose,
            Act::PastePoseMirrored,
            Act::ResetPose,
            Act::PaintWeights,
            Act::AddIk,
        ],
    );
    hairline_sep(ui);
    ran |= leaf_acts(
        ui,
        app,
        &[Act::DeleteKey, Act::ClearLocation, Act::ClearRotation, Act::ClearScale],
    );
    ran
}

fn body_weight_ops(app: &mut App, ui: &mut egui::Ui) -> bool {
    section_label(ui, tr("Brush"));
    elastic_scrub(ui, "mob_w_rad", tr("Radius"), &mut app.rig_ui.radius, 0.01, 5.0, 0.02, "", false);
    elastic_scrub(ui, "mob_w_str", tr("Strength"), &mut app.rig_ui.strength, 0.01, 1.0, 0.02, "", false);
    toggle_row(ui, tr("Normalize weights"), &mut app.rig_ui.normalize);
    toggle_row(ui, tr("Mirror X"), &mut app.rig_ui.mirror);
    hairline_sep(ui);
    section_label(ui, tr("Weights"));
    leaf_acts(
        ui,
        app,
        &[
            Act::WeightNormalizeAll,
            Act::WeightLimit4,
            Act::WeightSmoothAll,
            Act::WeightMirrorX,
        ],
    )
}
