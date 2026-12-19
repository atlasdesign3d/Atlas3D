//! Unified 40px Desktop Header Bar and pure-ASCII vector-icon main menu.

use crate::actions::Act;
use crate::app::{App, Mode};
use crate::render::Shading;
use crate::tr;
use crate::ui::icons::Icon;
use crate::ui::primitives::{
    dropdown_button, hairline_sep, hairline_vsep, icon_button, menu_row, primary_cta,
    segmented_bar_enabled, toggle_row,
};
use crate::ui::tokens::{self, space, type_scale};
use eframe::egui::{self, Margin, Pos2, RichText, Stroke, Vec2};

/// Map an application command to its native vector icon for menus and bars.
pub fn icon_for_act(a: Act) -> Option<Icon> {
    use Act::*;
    Some(match a {
        Home => Icon::Home,
        New => Icon::Plus,
        Open | Versions => Icon::Folder,
        Save | SaveAs | SaveVersion => Icon::Save,
        Import | ImportPcf | ImportUnity | Downloads | Sketchfab | Sfmlab => Icon::ArrowRight,
        ExportGlb | ExportObj | ExportStl | ExportPly | ExportFbx | ExportUsd | ExportUsdz
        | ExportBackup | BatchBackup | ImportBackup => Icon::Save,
        Library | SaveToLibrary => Icon::Sheet,
        Undo => Icon::Undo,
        Redo => Icon::Redo,
        Search => Icon::Search,
        Preferences => Icon::Settings,
        Duplicate | DuplicateLinked => Icon::Duplicate,
        Delete | DeleteMenu | DeleteKey | DeleteMarker => Icon::Trash,
        Rename | RenameMarker => Icon::Edit,
        MoveToCollection | NewCollection => Icon::FolderPlus,
        Hide => Icon::EyeOff,
        UnhideAll => Icon::Eye,
        SelectAll | SelectInvert | SelectionTools | SelectSameKind | SelectSameColor
        | SelectByName | SaveSelectionSet => Icon::Select,
        SelectNone => Icon::Close,
        ToolSelect => Icon::Select,
        ToolMove | Grab => Icon::Move,
        ToolRotate | Rotate => Icon::Rotate,
        ToolScale | Scale => Icon::Scale,
        ToggleEdit => Icon::Edit,
        ToggleSculpt | SculptDraw => Icon::BrushDraw,
        SculptSmooth => Icon::BrushSmooth,
        SculptGrab => Icon::BrushGrab,
        SculptInflate => Icon::BrushInflate,
        SculptFlatten => Icon::BrushFlatten,
        SculptMask => Icon::BrushMask,
        TogglePaintTexture | TogglePaintVertex | PaintDraw => Icon::Brush,
        PaintErase => Icon::Close,
        PaintBlur => Icon::Smooth,
        PaintClone => Icon::Duplicate,
        PaintFill => Icon::Material,
        TogglePose | AddBone | ExtrudeBone | ParentBone | AddHumanRig | AddAnimalRig | CreateControls | AddIk => Icon::Rig,
        CopyPose => Icon::Duplicate,
        PastePose | PastePoseMirrored => Icon::Sheet,
        ResetPose => Icon::Reset,
        PaintWeights | WeightAdd | WeightSubtract | WeightSmooth | WeightSet
        | WeightNormalizeAll | WeightLimit4 | WeightSmoothAll | WeightMirrorX => Icon::Brush,
        RemeshDualContour => Icon::Grid,
        UnwrapSlim | UvAutoSeam => Icon::Uv,
        Extrude => Icon::Extrude,
        Inset => Icon::Inset,
        Bevel => Icon::Bevel,
        LoopCut => Icon::LoopCut,
        Knife => Icon::Knife,
        Subdivide | SubdivideSmooth => Icon::Subdivide,
        ToggleSnap => Icon::Snap,
        ToggleMultiSelect => Icon::MultiSelect,
        ToggleProportional => Icon::Sliders,
        AddFx | NewFx | CrackOpenFx => Icon::Fx,
        FrameSelected => Icon::Focus,
        FrameAll => Icon::FrameAll,
        ViewCamera | SetActiveCamera | AlignCameraToView => Icon::Camera,
        ToggleOrtho => Icon::Ortho,
        ToggleXray => Icon::Eye,
        ShadingWire | ToggleWireOnTop => Icon::Wireframe,
        ShadingSolid => Icon::Mesh,
        ShadingMaterial | MaterialEditor => Icon::Material,
        NodeEditor => Icon::Nodes,
        UvEditor => Icon::Uv,
        ToggleTimeline => Icon::Timeline,
        ToggleSidebar => Icon::SidebarRight,
        ToggleStats => Icon::Sliders,
        ToggleToaster => Icon::Sun,
        CleanView | ShowAllPanels => Icon::FrameAll,
        InsertKey => Icon::Diamond,
        PlayPause => Icon::Play,
        JumpStart => Icon::JumpStart,
        JumpEnd => Icon::JumpEnd,
        PrevKey => Icon::PrevKey,
        NextKey => Icon::NextKey,
        ToggleAutoKey | RecordVoice => Icon::Record,
        ToggleOnion => Icon::Onion,
        ToggleMotionPaths => Icon::MotionPath,
        Sounds | AddSound => Icon::Audio,
        RenderImage | RenderTransparentPng | RenderTurntable | RenderAnimation | RenderGif | RenderMp4 | RenderWebm | RenderQueue => {
            Icon::Render
        }
        PieMain | PieMode | PieShading | PieView => Icon::Pie,
        Favorites => Icon::Star,
        ScriptEditor | ScriptConsole | RunScript | Addons | ReloadAddons => Icon::Nodes,
        ReportBug => Icon::Warning,
        AddPrim(_) => Icon::Mesh,
        AddCurve(_) => Icon::Curve,
        AddText => Icon::Text,
        AddLight(_) => Icon::Light,
        AddCamera => Icon::Camera,
        AddEmpty => Icon::Empty,
        AddArmature => Icon::Rig,
        AddLattice => Icon::Lattice,
        AddMetaball => Icon::Metaball,
        AddPencil | New2DAnimation | ToggleDraw | PenDraw => Icon::Curve,
        PenFill => Icon::Droplet,
        PenErase | PenEraseStroke => Icon::Close,
        AddInstance => Icon::Instance,
        AddEffect(_) => Icon::Emitter,
        AddWater(_) | AddTerrain(_) => Icon::World,
        AddJoint(_) | AddForceField(_) => Icon::Constraints,
        _ => return None,
    })
}

/// Clean vector-icon menu row wired directly to `Act` (replaces raw emoji menu buttons).
pub fn act_menu_row(ui: &mut egui::Ui, app: &mut App, a: Act) -> bool {
    let en = a.enabled(app);
    let active = crate::ux::act_active(app, a);
    let sc = if crate::ui::shell::is_touch_ui(ui.ctx()) {
        String::new()
    } else {
        a.shortcut_text()
    };
    let resp = menu_row(ui, icon_for_act(a), tr(a.label()), &sc, active, en);
    resp.context_menu(|ui| crate::ux::favorite_menu(ui, app, a));
    if en && resp.clicked() {
        a.run(app, ui.ctx());
        ui.close();
        return true;
    }
    false
}

/// Render a slice of commands as quiet vector menu rows.
pub fn menu_act_rows(ui: &mut egui::Ui, app: &mut App, acts: &[Act]) {
    for &a in acts {
        act_menu_row(ui, app, a);
    }
}

/// Shading mode + viewport overlays popup (Wireframe / Solid / Material / X-Ray / Grid).
pub fn shading_popup(app: &mut App, ui: &mut egui::Ui) {
    ui.set_min_width(188.0);
    for (mode, icon, label) in [
        (Shading::Wireframe, Icon::Wireframe, "Wireframe"),
        (Shading::Solid, Icon::Mesh, "Solid"),
        (Shading::Material, Icon::Material, "Material Preview"),
    ] {
        if menu_row(ui, Some(icon), tr(label), "", app.shading == mode, true).clicked() {
            app.shading = mode;
            ui.close();
        }
    }
    hairline_sep(ui);
    toggle_row(ui, tr("X-Ray"), &mut app.xray);
    toggle_row(ui, tr("Grid"), &mut app.show_grid);
    hairline_sep(ui);
    act_menu_row(ui, app, Act::PieShading);
}

fn shading_icon(s: Shading) -> Icon {
    match s {
        Shading::Wireframe => Icon::Wireframe,
        Shading::Solid => Icon::Mesh,
        Shading::Material => Icon::Material,
    }
}

/// Unified pure-ASCII vector-icon main menu (shared by Desktop Top Bar and Mobile Top-Right).
/// A submenu whose content scrolls when it is taller than the screen. On a
/// phone the Render (and other) submenus did not fit: trying to move them
/// with a finger tapped their entries instead of scrolling.
fn scroll_menu_button(ui: &mut egui::Ui, title: impl Into<egui::WidgetText>, add: impl FnOnce(&mut egui::Ui)) {
    ui.menu_button(title, |ui| {
        let max_h = (ui.ctx().content_rect().height() - 80.0).max(160.0);
        egui::ScrollArea::vertical().max_height(max_h).show(ui, add);
    });
}

pub fn main_menu(
    app: &mut App,
    ui: &mut egui::Ui,
    open_scene_outliner: &mut bool,
    compact: bool,
) {
    let t = tokens::of(ui);
    ui.set_min_width(248.0);
    egui::ScrollArea::vertical()
        .max_height((ui.ctx().content_rect().height() - 100.0).max(160.0))
        .show(ui, |ui| {
            if menu_row(ui, Some(Icon::Sheet), tr("Scene Objects"), "", false, true).clicked() {
                *open_scene_outliner = true;
                ui.close();
            }
            act_menu_row(ui, app, Act::Search);

            if compact {
                hairline_sep(ui);
                act_menu_row(ui, app, Act::Home);
                act_menu_row(ui, app, Act::Save);
                act_menu_row(ui, app, Act::RenderImage);
                hairline_sep(ui);
                act_menu_row(ui, app, Act::FrameSelected);
                act_menu_row(ui, app, Act::FrameAll);
                act_menu_row(ui, app, Act::ToggleOrtho);
                act_menu_row(ui, app, Act::ViewCamera);
                toggle_row(ui, tr("Grid"), &mut app.show_grid);
                act_menu_row(ui, app, Act::PieShading);
            }

            hairline_sep(ui);
            scroll_menu_button(ui, RichText::new(tr("File")).color(t.ink_primary), |ui| {
                ui.set_min_width(220.0);
                menu_act_rows(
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
                );
                hairline_sep(ui);
                scroll_menu_button(ui, RichText::new(tr("Export")).color(t.ink_primary), |ui| {
                    ui.set_min_width(220.0);
                    menu_act_rows(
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
                    );
                });
                if !app.prefs.recent.is_empty() {
                    scroll_menu_button(ui, RichText::new(tr("Open Recent")).color(t.ink_primary), |ui| {
                        for r in app.prefs.recent.clone() {
                            if menu_row(ui, Some(Icon::Folder), &r, "", false, true).clicked() {
                                let p = std::path::PathBuf::from(&r);
                                if app.is_dirty() {
                                    app.ui_state.confirm = Some(crate::app::Confirm::OpenPath(p));
                                } else {
                                    app.load_path(p);
                                }
                                ui.close();
                            }
                        }
                    });
                }
            });
            scroll_menu_button(ui, RichText::new(tr("Render")).color(t.ink_primary), |ui| {
                ui.set_min_width(220.0);
                menu_act_rows(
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
                );
            });
            scroll_menu_button(ui, RichText::new(tr("View")).color(t.ink_primary), |ui| {
                ui.set_min_width(220.0);
                menu_act_rows(
                    ui,
                    app,
                    &[
                        Act::AlignCameraToView,
                        Act::IsolateToggle,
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
                );
            });
            scroll_menu_button(ui, RichText::new(tr("Workspace")).color(t.ink_primary), |ui| {
                ui.set_min_width(200.0);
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
                        ui.close();
                    }
                }
            });
            scroll_menu_button(ui, RichText::new(tr("Scripting")).color(t.ink_primary), |ui| {
                ui.set_min_width(200.0);
                crate::ui_script::menu_items(ui, app);
            });
            scroll_menu_button(ui, RichText::new(tr("Modes")).color(t.ink_primary), |ui| {
                ui.set_min_width(200.0);
                menu_act_rows(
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
                );
            });
            scroll_menu_button(ui, RichText::new(tr("Look")).color(t.ink_primary), |ui| {
                ui.set_max_width(if app.prefs.touch { 340.0 } else { 320.0 });
                let mut en = app.scene.look.enabled;
                if toggle_row(ui, tr("Effects on"), &mut en).changed() {
                    Act::ToggleLook.run(app, ui.ctx());
                }
                if crate::ui_look::looks_grid(app, ui) {
                    ui.close();
                }
                hairline_sep(ui);
                menu_act_rows(ui, app, &[Act::SaveLook, Act::LookSettings]);
            });
            hairline_sep(ui);
            menu_act_rows(ui, app, &[Act::PieMain, Act::Favorites]);
            hairline_sep(ui);
            menu_act_rows(
                ui,
                app,
                &[Act::Preferences, Act::Help, Act::About, Act::ReportBug],
            );
        });
}

fn switch_desktop_mode(app: &mut App, ctx: &egui::Context, idx: usize) {
    match idx {
        0 => app.set_object_mode(),
        1 => {
            if app.mode != Mode::Edit {
                if app.mode != Mode::Object {
                    app.set_object_mode();
                }
                Act::ToggleEdit.run(app, ctx);
            }
        }
        2 => {
            if app.mode != Mode::Sculpt {
                if app.mode != Mode::Object {
                    app.set_object_mode();
                }
                Act::ToggleSculpt.run(app, ctx);
            }
        }
        3 => {
            if app.mode != Mode::Paint {
                if app.mode != Mode::Object {
                    app.set_object_mode();
                }
                Act::TogglePaintTexture.run(app, ctx);
            }
        }
        5 if app.mode != Mode::Draw => {
            Act::ToggleDraw.run(app, ctx);
        }
        4 if app.mode != Mode::Pose => {
            if app.mode != Mode::Object {
                app.set_object_mode();
            }
            Act::TogglePose.run(app, ctx);
        }
        _ => {}
    }
}

/// Scene switcher popover contents shared by Desktop Top Bar and Mobile Scene tab.
pub fn scene_bundle_popup(app: &mut App, ui: &mut egui::Ui) {
    let t = tokens::of(ui);
    let touch = tokens::is_touch(ui);
    let confirm_id = ui.make_persistent_id("scene_bundle_delete_confirm");
    let mut pending_del: Option<usize> = ui.data_mut(|d| d.get_temp(confirm_id));
    ui.set_min_width(if touch { 276.0 } else { 236.0 });
    if let Some(bundle) = app.project_bundle.clone() {
        let can_delete = bundle.scenes.len() > 1;
        if pending_del.is_some_and(|i| i >= bundle.scenes.len() || !can_delete) {
            pending_del = None;
        }
        let btn_w = if touch { 36.0 } else { 24.0 };
        let confirm_w = if touch { 76.0 } else { 62.0 };
        for (idx, entry) in bundle.scenes.iter().enumerate() {
            let active = idx == bundle.active_scene;
            let confirming = pending_del == Some(idx);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let row_h = tokens::row_height(ui);
                let act_w = if confirming {
                    confirm_w + btn_w + 6.0
                } else if can_delete {
                    btn_w * 3.0 + 6.0
                } else {
                    btn_w * 2.0 + 4.0
                };
                let name_w = (ui.available_width() - act_w).max(96.0);
                ui.allocate_ui(Vec2::new(name_w, row_h), |ui| {
                    if menu_row(ui, None, &entry.name, "", active, true).clicked() {
                        pending_del = None;
                        app.switch_bundle_scene(idx);
                        ui.close();
                    }
                });
                let sq = Vec2::new(btn_w, row_h);
                if confirming {
                    if icon_button(ui, Some(Icon::Trash), tr("Confirm"), true, Vec2::new(confirm_w, row_h))
                        .on_hover_text(tr("Delete"))
                        .clicked()
                    {
                        pending_del = None;
                        app.delete_bundle_scene_at(idx);
                        ui.close();
                    }
                    if icon_button(ui, Some(Icon::Close), "", false, sq)
                        .on_hover_text(tr("Cancel"))
                        .clicked()
                    {
                        pending_del = None;
                    }
                } else {
                    if icon_button(ui, Some(Icon::Edit), "", false, sq)
                        .on_hover_text(tr("Rename"))
                        .clicked()
                    {
                        pending_del = None;
                        app.ui_state.rename_scene_dialog = Some((idx, entry.name.clone()));
                        ui.close();
                    }
                    if icon_button(ui, Some(Icon::Duplicate), "", false, sq)
                        .on_hover_text(tr("Duplicate"))
                        .clicked()
                    {
                        pending_del = None;
                        app.duplicate_bundle_scene_at(idx);
                        ui.close();
                    }
                    if can_delete
                        && icon_button(ui, Some(Icon::Trash), "", false, sq)
                            .on_hover_text(tr("Delete"))
                            .clicked()
                    {
                        pending_del = Some(idx);
                    }
                }
            });
        }
        hairline_sep(ui);
        if menu_row(ui, Some(Icon::Plus), tr("New Scene"), "", false, true).clicked() {
            pending_del = None;
            app.new_bundle_scene();
            ui.close();
        }
    } else {
        pending_del = None;
        ui.label(
            RichText::new(tr("Open a project to add more scenes"))
                .size(type_scale::META)
                .color(t.ink_muted),
        );
        hairline_sep(ui);
        if menu_row(ui, Some(Icon::Home), tr("Projects Home"), "", false, true).clicked() {
            Act::Home.run(app, ui.ctx());
            ui.close();
        }
    }
    ui.data_mut(|d| {
        if let Some(i) = pending_del {
            d.insert_temp(confirm_id, i);
        } else {
            d.remove_temp::<usize>(confirm_id);
        }
    });
}

/// Docked 40px single-line Desktop Header Bar.
/// Returns the bottom Y coordinate of the header bar for toast anchoring.
pub fn show_desktop(
    app: &mut App,
    ui: &mut egui::Ui,
    timeline_open: &mut bool,
    open_scene_outliner: &mut bool,
) -> f32 {
    let t = tokens::of(ui);
    let frame = egui::Frame::NONE
        .fill(t.bg_panel)
        .inner_margin(Margin::symmetric(space::SM as i8, 4));

    let resp = egui::Panel::top("atlas_desktop_top_bar")
        .resizable(false)
        .exact_size(space::HEADER_DESKTOP)
        .frame(frame)
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = space::XS;
                let btn_sq = Vec2::new(30.0, space::ROW_DESKTOP);

                // Left: Home + project label (the name «ATLAS 3D» is already
                // in the window title, not repeated here)
                if icon_button(ui, Some(Icon::Home), "", false, btn_sq)
                    .on_hover_text(tr("Projects Home"))
                    .clicked()
                {
                    Act::Home.run(app, ui.ctx());
                }
                let proj = app.active_scene_title();
                ui.add_space(4.0);
                let scene_pill = dropdown_button(
                    ui,
                    None,
                    &proj,
                    false,
                    false,
                    Vec2::new(0.0, space::ROW_DESKTOP),
                )
                .on_hover_text(tr("Switch or manage scenes"));
                egui::Popup::menu(&scene_pill).show(|ui| scene_bundle_popup(app, ui));
                if app.is_dirty() {
                    let (dot_r, _) =
                        ui.allocate_exact_size(Vec2::new(8.0, 12.0), egui::Sense::hover());
                    ui.painter()
                        .circle_filled(dot_r.center(), 3.0, t.warn);
                }

                hairline_vsep(ui, 22.0);

                // Center-left: Connected segmented Mode Switcher (contextual enablement)
                let has_mesh = app.active_object().is_some_and(|o| o.mesh().is_some());
                let has_arm = app.active_armature_id().is_some();
                let has_pen = app.active_pencil().is_some();
                let mode_enabled = [
                    true,
                    has_mesh || has_arm || app.mode == Mode::Edit,
                    has_mesh || app.mode == Mode::Sculpt,
                    has_mesh || app.mode == Mode::Paint,
                    has_arm || app.mode == Mode::Pose,
                    has_pen || app.mode == Mode::Draw,
                ];
                let mut mode_idx = match app.mode {
                    Mode::Object => 0,
                    Mode::Edit => 1,
                    Mode::Sculpt => 2,
                    Mode::Paint => 3,
                    Mode::Pose => 4,
                    Mode::Draw => 5,
                };
                let mode_labels = [
                    tr("Object"),
                    tr("Edit"),
                    tr("Sculpt"),
                    tr("Paint"),
                    tr("Pose"),
                    tr("Draw"),
                ];
                if segmented_bar_enabled(
                    ui,
                    "desktop_mode_switcher",
                    &mode_labels,
                    &mode_enabled,
                    &mut mode_idx,
                    space::ROW_DESKTOP,
                ) {
                    switch_desktop_mode(app, ui.ctx(), mode_idx);
                }

                // Right cluster (laid out right-to-left so Render + Menu sit cleanly at trailing edge)
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = space::XS;

                    let menu_btn = icon_button(ui, Some(Icon::Menu), "", false, btn_sq)
                        .on_hover_text(tr("Menu"));
                    egui::Popup::menu(&menu_btn)
                        .show(|ui| main_menu(app, ui, open_scene_outliner, false));

                    // Single trailing Primary CTA on desktop
                    if primary_cta(
                        ui,
                        Some(Icon::Render),
                        tr("Render"),
                        Vec2::new(0.0, space::ROW_DESKTOP),
                    )
                    .on_hover_text(tr("Render Image"))
                    .clicked()
                    {
                        Act::RenderImage.run(app, ui.ctx());
                    }

                    hairline_vsep(ui, 22.0);

                    if icon_button(
                        ui,
                        Some(Icon::SidebarRight),
                        "",
                        app.prefs.show_sidebar,
                        btn_sq,
                    )
                    .on_hover_text(tr("Inspector"))
                    .clicked()
                    {
                        app.prefs.show_sidebar = !app.prefs.show_sidebar;
                    }

                    if icon_button(ui, Some(Icon::Timeline), "", *timeline_open, btn_sq)
                        .on_hover_text(tr("Show Timeline"))
                        .clicked()
                    {
                        *timeline_open = !*timeline_open;
                    }

                    if icon_button(ui, Some(Icon::Camera), "", app.camera_view, btn_sq)
                        .on_hover_text(tr("Camera View"))
                        .clicked()
                    {
                        Act::ViewCamera.run(app, ui.ctx());
                    }

                    if icon_button(ui, Some(Icon::Grid), "", app.show_grid, btn_sq)
                        .on_hover_text(tr("Grid"))
                        .clicked()
                    {
                        app.show_grid = !app.show_grid;
                    }

                    let shade_btn = dropdown_button(
                        ui,
                        Some(shading_icon(app.shading)),
                        "",
                        false,
                        false,
                        Vec2::new(38.0, space::ROW_DESKTOP),
                    )
                    .on_hover_text(tr("Shading"));
                    egui::Popup::menu(&shade_btn).show(|ui| shading_popup(app, ui));

                    hairline_vsep(ui, 22.0);

                    let redo = ui.add_enabled_ui(app.history.can_redo(), |ui| {
                        icon_button(ui, Some(Icon::Redo), "", false, btn_sq)
                    });
                    if redo.inner.on_hover_text(tr("Redo")).clicked() {
                        app.redo();
                    }

                    let undo = ui.add_enabled_ui(app.history.can_undo(), |ui| {
                        icon_button(ui, Some(Icon::Undo), "", false, btn_sq)
                    });
                    if undo.inner.on_hover_text(tr("Undo")).clicked() {
                        app.undo();
                    }
                    // Room between Undo and the mode tabs: on a tablet a
                    // finger meant for one often hit the other.
                    ui.add_space(if crate::ui::shell::is_touch_ui(ui.ctx()) { space::XS * 4.0 } else { space::XS });
                    hairline_vsep(ui, 22.0);
                });
            });
        });

    let rect = resp.response.rect;
    let y = rect.bottom() - 0.5;
    ui.painter().line_segment(
        [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
        Stroke::new(1.0, t.hairline),
    );
    rect.bottom()
}
