//! Window layout: top bar, toolbar, outliner + properties, timeline, status
//! bar and dialogs. Every button uses the same commands as the shortcuts.

use crate::actions::Act;
use crate::app::{App, Confirm, EditSelMode, Mode, PropsTab, Tool};
use crate::render::Shading;
use crate::tr;
use atlas_core::anim::Interp;
use atlas_core::curve::CurvePreset;
use atlas_core::glam::Vec3;
use atlas_core::i18n::Lang;
use atlas_core::deform::{CastShape, ShrinkMode};
use atlas_core::modifiers::ModKind;
use atlas_core::particles::FxPreset;
use atlas_core::primitives::Primitive;
use atlas_core::scene::*;
use atlas_core::world::{TerrainPreset, WaterPreset};
use eframe::egui::{self, Color32, RichText};

use crate::theme::ACCENT;
use atlas_core::forces::FieldKind;
use atlas_core::joints::JointKind;
const KEYED: Color32 = Color32::from_rgb(222, 190, 40);

/// Button for a command: icon + translated label + shortcut, greyed if it
/// cannot run now. Returns true if it ran.
pub fn act_button(ui: &mut egui::Ui, app: &mut App, a: Act, menu: bool) -> bool {
    let en = a.enabled(app);
    let mark = if menu && crate::ux::act_active(app, a) { "✓ " } else { "" };
    let text = format!("{mark}{}  {}", a.icon(), tr(a.label()));
    let mut b = egui::Button::new(text);
    if menu {
        b = b.shortcut_text(a.shortcut_text());
    }
    let r = ui.add_enabled(en, b);
    r.context_menu(|ui| crate::ux::favorite_menu(ui, app, a));
    if r.clicked() {
        a.run(app, ui.ctx());
        if menu {
            ui.close();
        }
        return true;
    }
    false
}

fn menu_acts(ui: &mut egui::Ui, app: &mut App, acts: &[Act]) {
    for a in acts {
        act_button(ui, app, *a, true);
    }
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    if compact_layout(app, &ctx) {
        mobile_layout(app, ui);
        windows(app, &ctx);
        return;
    }
    top_bar(app, ui);
    status_bar(app, ui);
    if app.prefs.show_timeline {
        timeline(app, ui);
    }
    if app.prefs.show_toolbar {
        toolbar(app, ui);
    }
    if app.prefs.show_sidebar {
        sidebar(app, ui);
    }
    egui::CentralPanel::no_frame().show(ui, |ui| crate::viewport::show(app, ui));
    windows(app, &ctx);
}

fn compact_layout(app: &App, ctx: &egui::Context) -> bool {
    let rect = ctx.content_rect();
    cfg!(target_os = "android")
        || (app.prefs.touch && (rect.width() <= 1100.0 || rect.height() <= 550.0))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MobilePanel {
    Objects,
    Properties,
    Timeline,
}

fn mobile_layout(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let panel_id = egui::Id::unique("mobile_panel");
    let mut panel = ctx.data(|data| data.get_temp::<MobilePanel>(panel_id));
    match app.ui_state.ux.panel_hint.take() {
        Some(crate::ux::PanelHint::Close) => panel = None,
        Some(crate::ux::PanelHint::Timeline) => panel = Some(MobilePanel::Timeline),
        Some(crate::ux::PanelHint::Properties) => panel = Some(MobilePanel::Properties),
        None => {}
    }
    egui::Panel::top("mobile_top").show(ui, |ui| {
        ui.spacing_mut().interact_size.y = app.prefs.touch_button_size;
        egui::ScrollArea::horizontal().auto_shrink([false, true]).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.menu_button(RichText::new("ATLAS 3D").strong().color(ACCENT), |ui| {
                    menu_acts(ui, app, &[Act::Home, Act::New, Act::Open, Act::Versions, Act::Library, Act::SaveToLibrary, Act::Downloads, Act::ExportBackup, Act::ImportBackup, Act::Save, Act::SaveAs, Act::Import,
                        Act::Undo, Act::Redo, Act::Preferences, Act::RenderImage, Act::ToggleStats, Act::ReportBug]);
                });
                ui.menu_button(format!("{} {}", app.prefs.workspace.icon(), tr(app.prefs.workspace.name())), |ui| {
                    for ws in atlas_core::ux::Workspace::ALL {
                        if ui.add(egui::Button::selectable(app.prefs.workspace == ws, format!("{} {}", ws.icon(), tr(ws.name())))).on_hover_text(tr(ws.tip())).clicked() {
                            crate::ux::apply_workspace(app, ws);
                            ui.close();
                        }
                    }
                });
                ui.menu_button(tr("Scripting"), |ui| crate::ui_script::menu_items(ui, app));
                ui.menu_button(tr(match app.mode {
                    Mode::Object => "Object Mode",
                    Mode::Edit => "Edit Mode",
                    Mode::Sculpt => "Sculpt Mode",
                    Mode::Pose => "Pose Mode",
                    Mode::Paint if app.paint.target == crate::paint_tool::PaintTarget::Vertex => "Vertex Paint Mode",
                    Mode::Paint => "Texture Paint Mode",
                }), |ui| menu_acts(ui, app, &[Act::ToggleEdit, Act::TogglePose, Act::ToggleSculpt, Act::TogglePaintTexture, Act::TogglePaintVertex]));
                for (choice, label) in [
                    (MobilePanel::Objects, tr("Scene Objects")),
                    (MobilePanel::Properties, tr("Properties")),
                    (MobilePanel::Timeline, tr("Timeline")),
                ] {
                    if ui.add(egui::Button::selectable(panel == Some(choice), label)).clicked() {
                        panel = (panel != Some(choice)).then_some(choice);
                    }
                }
                if app.mode == Mode::Edit {
                    if ui.selectable_label(app.sel_mode == EditSelMode::Vertex, format!("• {}", tr("Vertex"))).clicked() {
                        app.set_edit_sel_mode(EditSelMode::Vertex);
                    }
                    if ui.selectable_label(app.sel_mode == EditSelMode::Edge, format!("╱ {}", tr("Edge"))).clicked() {
                        app.set_edit_sel_mode(EditSelMode::Edge);
                    }
                    if ui.selectable_label(app.sel_mode == EditSelMode::Face, format!("◼ {}", tr("Face"))).clicked() {
                        app.set_edit_sel_mode(EditSelMode::Face);
                    }
                }
                let snap_label = if app.snap { format!("🧲 {}", tr("Snap On")) } else { format!("🧲 {}", tr("Snap")) };
                if ui.selectable_label(app.snap, snap_label).clicked() {
                    app.toggle_snap();
                }
                let multi_label = if app.multi_select { format!("☑ {}", tr("Multi-Select On")) } else { format!("☐ {}", tr("Multi-Select")) };
                if ui.selectable_label(app.multi_select, multi_label).clicked() {
                    app.toggle_multi_select();
                }
                if ui.button(tr("Search")).clicked() {
                    Act::Search.run(app, &ctx);
                }
                crate::ui_look::looks_button(app, ui);
                if ui.button("◔").on_hover_text(tr("Quick Menu (Pie)")).clicked() {
                    Act::PieMain.run(app, &ctx);
                }
                if ui.button("★").on_hover_text(tr("Favorites")).clicked() {
                    Act::Favorites.run(app, &ctx);
                }
                ui.menu_button("👁", |ui| {
                    menu_acts(ui, app, &[Act::ToggleStats, Act::ToggleFaceOrientation, Act::ToggleWireOnTop, Act::CycleMatcap, Act::ToolRuler, Act::ToolAnnotate, Act::ClearAnnotations]);
                });
            });
        });
    });
    if panel == Some(MobilePanel::Timeline) {
        let h = ctx.content_rect().height();
        let height = if app.graph.open || app.dope.open { (h * 0.55).clamp(160.0, 420.0) } else { (h * 0.36).clamp(88.0, 156.0) };
        egui::Panel::bottom(if app.graph.open { "mobile_graph" } else if app.dope.open { "mobile_dope" } else { "mobile_timeline" }).resizable(false).exact_size(height).show(ui, |ui| {
            ui.spacing_mut().interact_size.y = app.prefs.touch_button_size.min(40.0);
            timeline_contents(app, ui, true);
        });
    } else if app.prefs.show_toolbar {
        touch_toolbar(app, ui);
    }
    egui::CentralPanel::no_frame().show(ui, |ui| crate::viewport::show(app, ui));

    if let Some(current @ (MobilePanel::Objects | MobilePanel::Properties)) = panel {
        let rect = ctx.content_rect();
        let title = match current {
            MobilePanel::Objects => tr("Scene Objects"),
            MobilePanel::Properties => tr("Properties"),
            MobilePanel::Timeline => tr("Timeline"),
        };
        let mut open = true;
        let width = rect.width() * 0.46;
        egui::Window::new(title)
            .id(egui::Id::unique("mobile_panel_window"))
            .open(&mut open)
            .resizable(false)
            .anchor(egui::Align2::RIGHT_CENTER, egui::vec2(-8.0, 0.0))
            .fixed_size(egui::vec2(width.max(160.0), (rect.height() * 0.58).max(90.0)))
            .show(&ctx, |ui| match current {
                MobilePanel::Objects => {
                    ui.menu_button(tr("Add"), |ui| add_menu_items(ui, app));
                    egui::ScrollArea::vertical().show(ui, |ui| outliner(app, ui));
                }
                MobilePanel::Properties => properties(app, ui),
                MobilePanel::Timeline => unreachable!(),
            });
        if !open {
            panel = None;
        }
    }
    ctx.data_mut(|data| {
        if let Some(panel) = panel {
            data.insert_temp(panel_id, panel);
        } else {
            data.remove::<MobilePanel>(panel_id);
        }
    });
}

// ------------------------------------------------------------------ top bar

fn add_menu_items(ui: &mut egui::Ui, app: &mut App) {
    if app.mode == Mode::Edit && app.active_object().is_some_and(|o| o.armature().is_some()) {
        ui.label(RichText::new(tr("Bone")).weak());
        menu_acts(ui, app, &[Act::AddBone, Act::ExtrudeBone, Act::ParentBone]);
        return;
    }
    ui.label(RichText::new(tr("Mesh")).weak());
    for p in Primitive::ALL {
        act_button(ui, app, Act::AddPrim(p), true);
    }
    if app.mode == Mode::Object {
        ui.separator();
        ui.label(RichText::new(tr("Curve")).weak());
        for p in CurvePreset::ALL {
            act_button(ui, app, Act::AddCurve(p), true);
        }
        act_button(ui, app, Act::AddText, true);
        ui.label(RichText::new(tr("World")).weak());
        ui.menu_button(format!("🌊  {}", tr("Water")), |ui| {
            for p in WaterPreset::ALL {
                act_button(ui, app, Act::AddWater(p), true);
            }
        });
        ui.menu_button(format!("▲  {}", tr("Terrain")), |ui| {
            for p in TerrainPreset::ALL {
                act_button(ui, app, Act::AddTerrain(p), true);
            }
        });
        ui.separator();
        ui.label(RichText::new(tr("Light")).weak());
        menu_acts(ui, app, &[Act::AddLight(LightKind::Point), Act::AddLight(LightKind::Sun), Act::AddLight(LightKind::Spot)]);
        ui.separator();
        menu_acts(ui, app, &[Act::AddCamera, Act::AddEmpty, Act::AddArmature, Act::AddHumanRig, Act::AddLattice, Act::AddMetaball, Act::AddVideoPlane, Act::AddInstance]);
        ui.separator();
        ui.menu_button(format!("◎  {}", tr("Effect")), |ui| {
            for p in FxPreset::MENU {
                act_button(ui, app, Act::AddEffect(p), true);
            }
        });
        ui.menu_button(format!("🔗  {}", tr("Physics")), |ui| {
            ui.label(RichText::new(tr("Joint")).weak());
            for k in JointKind::ALL {
                act_button(ui, app, Act::AddJoint(k), true);
            }
            ui.separator();
            ui.label(RichText::new(tr("Force Field")).weak());
            for k in FieldKind::ALL {
                act_button(ui, app, Act::AddForceField(k), true);
            }
        });
    }
}

fn top_bar(app: &mut App, ui: &mut egui::Ui) {
    egui::Panel::top("top").show(ui, |ui| {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.label(RichText::new("ATLAS 3D").strong().color(ACCENT));
            ui.menu_button(tr("File"), |ui| {
                menu_acts(ui, app, &[Act::Home, Act::New, Act::Open, Act::Versions, Act::Library, Act::SaveToLibrary, Act::Downloads, Act::ExportBackup, Act::ImportBackup, Act::Save, Act::SaveAs]);
                if !app.prefs.recent.is_empty() {
                    ui.menu_button(format!("🕘  {}", tr("Open Recent")), |ui| {
                        for r in app.prefs.recent.clone() {
                            if ui.button(&r).clicked() {
                                if app.is_dirty() {
                                    app.ui_state.confirm = Some(Confirm::OpenPath(r.into()));
                                } else {
                                    app.load_path(r.into());
                                }
                                ui.close();
                            }
                        }
                    });
                }
                ui.separator();
                menu_acts(ui, app, &[Act::Import, Act::ImportPcf]);
                ui.menu_button(format!("📤  {}", tr("Export")), |ui| menu_acts(ui, app, &[Act::ExportGlb, Act::ExportObj, Act::ExportStl, Act::ExportFbx, Act::ExportUsd, Act::ExportUsdz, Act::ExportPly]));
                ui.separator();
                menu_acts(ui, app, &[Act::Preferences, Act::Quit]);
            });
            ui.menu_button(tr("Edit"), |ui| {
                menu_acts(ui, app, &[Act::Undo, Act::Redo, Act::UndoHistory]);
                ui.separator();
                menu_acts(ui, app, &[Act::SelectAll, Act::SelectNone, Act::SelectInvert, Act::SelectionTools]);
                if app.mode == Mode::Object {
                    menu_acts(ui, app, &[Act::SelectParent, Act::SelectChildren, Act::SelectDescendants]);
                }
                if app.mode == Mode::Edit {
                    menu_acts(ui, app, &[Act::SelectLinked, Act::SelectEdgeLoop, Act::SelectEdgeRing]);
                }
                ui.separator();
                menu_acts(ui, app, &[Act::Search, Act::Preferences]);
            });
            ui.menu_button(tr("Add"), |ui| add_menu_items(ui, app));
            if app.mode == Mode::Paint {
                ui.menu_button(tr("Paint"), |ui| {
                    menu_acts(ui, app, &[Act::PaintDraw, Act::PaintErase, Act::PaintBlur, Act::PaintClone, Act::PaintFill]);
                    ui.separator();
                    menu_acts(ui, app, &[Act::PaintNewTexture, Act::PaintExportPng, Act::PaintFillAll, Act::PaintClearColors]);
                    ui.separator();
                    menu_acts(ui, app, &[Act::UvEditor, Act::TogglePaintTexture, Act::TogglePaintVertex]);
                });
            } else if app.mode == Mode::Sculpt {
                ui.menu_button(tr("Sculpt"), |ui| {
                    menu_acts(ui, app, &[Act::SculptDraw, Act::SculptSmooth, Act::SculptGrab, Act::SculptInflate, Act::SculptFlatten, Act::SculptMask, Act::SculptClayStrips, Act::SculptPinch, Act::SculptCrease, Act::SculptSnakeHook, Act::SculptLayer, Act::SculptScrape, Act::SculptStamp, Act::SculptRemesh, Act::SculptDynamic, Act::MultiresAdd, Act::MultiresLower, Act::MultiresHigher, Act::SculptRadius, Act::SculptStrength]);
                    ui.separator();
                    menu_acts(ui, app, &[Act::MaskClear, Act::MaskInvert, Act::MaskSmooth]);
                    ui.separator();
                    menu_acts(ui, app, &[Act::MaterialEditor, Act::NodeEditor, Act::UvEditor, Act::ToggleSculpt]);
                });
            } else if app.mode == Mode::Object {
                ui.menu_button(tr("Object"), |ui| {
                    menu_acts(ui, app, &[Act::Grab, Act::Rotate, Act::Scale]);
                    ui.separator();
                    menu_acts(ui, app, &[Act::Duplicate, Act::DuplicateLinked, Act::Delete, Act::Join, Act::Group, Act::Ungroup, Act::MakeSingleUser]);
                    ui.separator();
                    menu_acts(ui, app, &[Act::Rename, Act::MoveToCollection, Act::NewCollection]);
                    ui.separator();
                    ui.menu_button(format!("⟲  {}", tr("Clear")), |ui| menu_acts(ui, app, &[Act::ClearLocation, Act::ClearRotation, Act::ClearScale]));
                    menu_acts(ui, app, &[Act::ApplyTransform, Act::OriginToGeometry, Act::ApplyModifiers, Act::ConvertToMesh, Act::ReducePolygons]);
                    ui.menu_button(tr("Add Modifier"), |ui| { for i in 0..ModKind::TEMPLATES.len() { menu_acts(ui, app, &[Act::AddModifier(i)]); } });
                    menu_acts(ui, app, &atlas_core::csg::BooleanOp::ALL.map(Act::Boolean));
                    ui.separator();
                    menu_acts(ui, app, &[Act::ShadeSmooth, Act::ShadeFlat]);
                    ui.separator();
                    menu_acts(ui, app, &[Act::MaterialEditor, Act::NodeEditor, Act::ToggleSculpt, Act::TogglePaintTexture, Act::TogglePaintVertex, Act::UvEditor]);
                    ui.separator();
                    menu_acts(ui, app, &[Act::Parent, Act::ParentArmature, Act::ClearParent, Act::ClearConstraints, Act::SetActiveCamera]);
                    ui.menu_button(format!("🎬  {}", tr("Camera Motion")), |ui| {
                        let shakes: Vec<Act> = atlas_core::camera_fx::ShakeStyle::ALL.iter().map(|s| Act::CameraShake(*s)).collect();
                        menu_acts(ui, app, &shakes);
                        menu_acts(ui, app, &[Act::ShakeOff]);
                        ui.separator();
                        menu_acts(ui, app, &[Act::LookAtSelected, Act::FollowSelected, Act::ClearLookFollow]);
                    });
                    ui.separator();
                    ui.menu_button(format!("✛  {}", tr("Snap")), |ui| menu_acts(ui, app, &[Act::CursorToSelected, Act::SelectionToCursor, Act::CursorToOrigin]));
                    menu_acts(ui, app, &[Act::Hide, Act::UnhideAll]);
                });
            } else if app.mode == Mode::Pose {
                ui.menu_button(tr("Pose"), |ui| {
                    menu_acts(ui, app, &[Act::Grab, Act::Rotate, Act::Scale]);
                    ui.separator();
                    menu_acts(ui, app, &[Act::InsertKey, Act::DeleteKey]);
                    ui.separator();
                    menu_acts(ui, app, &[Act::AddIk]);
                    ui.separator();
                    menu_acts(ui, app, &[Act::ClearLocation, Act::ClearRotation, Act::ClearScale]);
                    ui.separator();
                    menu_acts(ui, app, &[Act::TogglePose]);
                });
            } else if app.active_object().is_some_and(|o| o.armature().is_some()) {
                ui.menu_button(tr("Armature"), |ui| {
                    menu_acts(ui, app, &[Act::AddBone, Act::ExtrudeBone, Act::ParentBone, Act::Delete]);
                    ui.separator();
                    menu_acts(ui, app, &[Act::AddIk, Act::ToggleEdit]);
                });
            } else {
                ui.menu_button(tr("Mesh"), |ui| {
                    menu_acts(ui, app, &[Act::Grab, Act::Rotate, Act::Scale]);
                    ui.separator();
                    menu_acts(ui, app, &[
                        Act::Extrude,
                        Act::Inset,
                        Act::Bevel,
                        Act::LoopCut,
                        Act::Knife,
                        Act::Connect,
                        Act::Dissolve,
                        Act::Fill,
                        Act::FillHoles,
                        Act::BridgeEdgeLoops,
                        Act::Subdivide,
                        Act::SubdivideSmooth,
                        Act::Duplicate,
                    ]);
                    ui.separator();
                    menu_acts(ui, app, &[Act::SelectEdgeLoop, Act::SelectEdgeRing]);
                    ui.separator();
                    menu_acts(ui, app, &[Act::MergeCenter, Act::MergeByDistance, Act::Delete]);
                    ui.separator();
                    menu_acts(ui, app, &[Act::Spin, Act::Screw, Act::Rip]);
                    ui.menu_button(format!("⇱  {}", tr("Separate")), |ui| menu_acts(ui, app, &[Act::SeparateSelection, Act::SeparateLoose]));
                    ui.menu_button(format!("⇔  {}", tr("Vertex Tools")), |ui| {
                        menu_acts(ui, app, &[Act::SlideVertex, Act::ShrinkFatten, Act::SmoothVertices]);
                        ui.separator();
                        menu_acts(ui, app, &[Act::FlattenX, Act::FlattenY, Act::FlattenZ]);
                    });
                    ui.menu_button(format!("┄  {}", tr("Edge Marks")), |ui| menu_acts(ui, app, &[Act::MarkSeam, Act::ClearSeam, Act::MarkSharp, Act::ClearSharp]));
                    ui.menu_button(format!("▤  {}", tr("Vertex Groups")), |ui| {
                        menu_acts(ui, app, &[Act::GroupNew, Act::GroupAssign, Act::GroupRemove, Act::GroupSelect, Act::GroupDeselect]);
                    });
                    menu_acts(ui, app, &[Act::ToggleProportional]);
                    ui.separator();
                    menu_acts(ui, app, &[Act::FlipNormals, Act::RecalcNormals]);
                    if app.active_object().is_some_and(|o| matches!(o.kind, ObjKind::Curve(_))) {
                        ui.separator();
                        menu_acts(ui, app, &[Act::CurveAddPoint, Act::CurveRemovePoint]);
                    }
                    ui.separator();
                    ui.menu_button(format!("◩  {}", tr("UV Unwrap")), |ui| {
                        menu_acts(ui, app, &[Act::MaterialEditor, Act::UvEditor, Act::UnwrapSmart, Act::UnwrapBox, Act::UnwrapPlanar, Act::UnwrapCylindrical, Act::UnwrapSpherical, Act::UvClear]);
                    });
                    ui.separator();
                    menu_acts(ui, app, &[Act::CursorToSelected, Act::SelectionToCursor]);
                });
            }
            ui.menu_button(tr("View"), |ui| {
                menu_acts(ui, app, &[Act::FrameSelected, Act::FrameAll]);
                ui.separator();
                menu_acts(ui, app, &[Act::PieMain, Act::PieMode, Act::PieShading, Act::PieView, Act::Favorites]);
                ui.separator();
                menu_acts(ui, app, &[Act::ViewFront, Act::ViewBack, Act::ViewRight, Act::ViewLeft, Act::ViewTop, Act::ViewBottom, Act::ViewCamera, Act::ToggleOrtho]);
                ui.separator();
                menu_acts(ui, app, &[Act::ToggleStats, Act::ToggleFaceOrientation, Act::ToggleWireOnTop, Act::CycleMatcap]);
                menu_acts(ui, app, &[Act::ToolRuler, Act::ToolAnnotate, Act::ClearAnnotations]);
                ui.separator();
                ui.checkbox(&mut app.prefs.show_toolbar, tr("Show Toolbar"));
                ui.checkbox(&mut app.prefs.show_sidebar, tr("Show Properties"));
                ui.checkbox(&mut app.prefs.show_timeline, tr("Show Timeline"));
                ui.checkbox(&mut app.show_grid, tr("Show Grid"));
                ui.separator();
                menu_acts(ui, app, &[Act::DopeSheet, Act::GraphEditor, Act::ToggleMotionPaths]);
                ui.menu_button(format!("◐  {}", tr("Onion Skin")), |ui| crate::onion::settings_ui(app, ui));
                ui.checkbox(&mut app.prefs.show_stats, tr("Show Statistics"));
            });
            ui.menu_button(tr("Animation"), |ui| {
                menu_acts(ui, app, &[Act::InsertKey, Act::DeleteKey, Act::ClearAnimation, Act::SaveAction, Act::AddAction, Act::BakeActions]);
                ui.separator();
                menu_acts(ui, app, &[Act::DopeSheet, Act::GraphEditor, Act::ToggleOnion, Act::ToggleMotionPaths]);
                ui.separator();
                menu_acts(ui, app, &[Act::AddMarker, Act::BindCameraToMarker, Act::PrevMarker, Act::NextMarker, Act::TogglePreviewRange]);
                ui.separator();
                menu_acts(ui, app, &[Act::AddSound, Act::RecordVoice, Act::StopRecording, Act::Sounds]);
                menu_acts(ui, app, &[Act::BakePhysics, Act::ClearSimCache]);
                ui.separator();
                menu_acts(ui, app, &[Act::PlayPause, Act::JumpStart, Act::JumpEnd, Act::PrevKey, Act::NextKey]);
                ui.separator();
                ui.checkbox(&mut app.auto_key, format!("⏺ {}", tr("Auto Keying")));
            });
            ui.menu_button(tr("Render"), |ui| {
                menu_acts(ui, app, &[Act::RenderImage, Act::RenderAnimation, Act::RenderGif, Act::RenderMp4, Act::RenderQueue, Act::BakeTextures]);
                ui.separator();
                ui.menu_button(format!("{}  {}", crate::ui_look::ICON, tr("Looks")), |ui| {
                    let acts: Vec<Act> = atlas_core::look::LookPreset::ALL.iter().map(|p| Act::ApplyLook(*p)).collect();
                    menu_acts(ui, app, &acts);
                });
                menu_acts(ui, app, &[Act::ToggleLook, Act::SaveLook, Act::LookSettings, Act::FocusOnSelected]);
            });
            ui.menu_button(tr("Scripting"), |ui| crate::ui_script::menu_items(ui, app));
            ui.menu_button(tr("Help"), |ui| menu_acts(ui, app, &[Act::Shortcuts, Act::Welcome, Act::ReportBug, Act::About]));

        });
    });
    egui::Panel::top("workspaces").show(ui, |ui| crate::ux::workspace_tabs(app, ui));
    egui::Panel::top("header").show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            // Mode switch: always visible.
            let edit = app.mode == Mode::Edit;
            let pose = app.mode == Mode::Pose;
            let sculpt = app.mode == Mode::Sculpt;
            let paint = app.mode == Mode::Paint;
            let tex_paint = paint && app.paint.target == crate::paint_tool::PaintTarget::Texture;
            let vtx_paint = paint && !tex_paint;
            if ui.selectable_label(!edit && !sculpt && !paint, format!("⬢ {}", tr("Object Mode"))).on_hover_text("Tab").clicked() && (edit || sculpt || paint) {
                app.set_object_mode();
            }
            let can_edit = Act::ToggleEdit.enabled(app);
            if ui.add_enabled(can_edit, egui::Button::selectable(edit, format!("✏ {}", tr("Edit Mode")))).on_hover_text("Tab").clicked() && !edit {
                app.toggle_edit();
            }
            let can_pose = Act::TogglePose.enabled(app);
            if ui.add_enabled(can_pose, egui::Button::selectable(pose, format!("☠ {}", tr("Pose Mode")))).on_hover_text("Ctrl+Tab").clicked() && !pose {
                app.toggle_pose();
            }
            if ui
                .add_enabled(Act::ToggleSculpt.enabled(app), egui::Button::selectable(sculpt, format!("✎ {}", tr("Sculpt Mode"))))
                .on_hover_text("V")
                .clicked()
            {
                app.toggle_sculpt();
            }
            if ui
                .add_enabled(Act::TogglePaintTexture.enabled(app), egui::Button::selectable(tex_paint, format!("🖌 {}", tr("Texture Paint"))))
                .on_hover_text(tr("Paint on the texture image (P)"))
                .clicked()
            {
                app.toggle_paint(crate::paint_tool::PaintTarget::Texture);
            }
            if ui
                .add_enabled(Act::TogglePaintVertex.enabled(app), egui::Button::selectable(vtx_paint, format!("▦ {}", tr("Vertex Paint"))))
                .on_hover_text(tr("Paint colors on the vertices (Shift+P)"))
                .clicked()
            {
                app.toggle_paint(crate::paint_tool::PaintTarget::Vertex);
            }
            if edit {
                ui.separator();
                if ui.selectable_label(app.sel_mode == EditSelMode::Vertex, format!("• {}", tr("Vertex"))).on_hover_text("1").clicked() {
                    app.set_edit_sel_mode(EditSelMode::Vertex);
                }
                if ui.selectable_label(app.sel_mode == EditSelMode::Edge, format!("╱ {}", tr("Edge"))).on_hover_text("2").clicked() {
                    app.set_edit_sel_mode(EditSelMode::Edge);
                }
                if ui.selectable_label(app.sel_mode == EditSelMode::Face, format!("◼ {}", tr("Face"))).on_hover_text("3").clicked() {
                    app.set_edit_sel_mode(EditSelMode::Face);
                }
                crate::mesh_tools::proportional_controls(app, ui);
            }
            ui.separator();
            let snap_tip = format!("{} (Shift+Tab)", tr("Toggle Snap Magnet"));
            let snap_label = if app.snap { format!("🧲 {}", tr("Snap On")) } else { format!("🧲 {}", tr("Snap")) };
            if ui.selectable_label(app.snap, snap_label).on_hover_text(snap_tip).clicked() {
                app.toggle_snap();
            }
            let multi_tip = tr("Multi-Select (Shift)");
            let multi_label = if app.multi_select { format!("☑ {}", tr("Multi-Select On")) } else { format!("☐ {}", tr("Multi-Select")) };
            if ui.selectable_label(app.multi_select, multi_label).on_hover_text(multi_tip).clicked() {
                app.toggle_multi_select();
            }

        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let lang = match app.prefs.lang {
                    Lang::En => "🌐 EN",
                    Lang::Es => "🌐 ES",
                };
                if ui.button(lang).on_hover_text(tr("Change language")).clicked() {
                    Act::ToggleLanguage.run(app, ui.ctx());
                }
                ui.separator();
                crate::ui_look::looks_button(app, ui);
                ui.menu_button(format!("👁 {}", tr("Overlays")), |ui| {
                    menu_acts(ui, app, &[Act::ToggleStats, Act::ToggleFaceOrientation, Act::ToggleWireOnTop, Act::CycleMatcap]);
                    ui.separator();
                    menu_acts(ui, app, &[Act::ToolRuler, Act::ToolAnnotate, Act::ClearAnnotations]);
                });
                ui.toggle_value(&mut app.xray, "◐").on_hover_text(format!("{} (Alt+Z)", tr("X-Ray")));
                for (s, icon, name) in [(Shading::Material, "🌕", "Material Preview"), (Shading::Solid, "⬤", "Solid"), (Shading::Wireframe, "◯", "Wireframe")] {
                    ui.selectable_value(&mut app.shading, s, icon).on_hover_text(format!("{} (Z)", tr(name)));
                }
                ui.separator();
                if ui.button(format!("🔍 {}", tr("Search"))).on_hover_text("F3").clicked() {
                    app.ui_state.palette = Some(String::new());
                }
                let star = ui.button("★").on_hover_text(format!("{} (Q)", tr("Favorites")));
                if star.clicked() {
                    app.ui_state.ux.favorites_at = Some(star.rect.left_bottom());
                }
                if ui.button("◔").on_hover_text(format!("{} (Z ` Tab)", tr("Quick Menu (Pie)"))).clicked() {
                    Act::PieMain.run(app, ui.ctx());
                }
                if ui.add_enabled(app.history.can_redo(), egui::Button::new("⟳")).on_hover_text(format!("{} (Ctrl+Shift+Z)", tr("Redo"))).clicked() {
                    app.redo();
                }
                if ui.add_enabled(app.history.can_undo(), egui::Button::new("⟲")).on_hover_text(format!("{} (Ctrl+Z)", tr("Undo"))).clicked() {
                    app.undo();
                }
                if ui.button("💾").on_hover_text(format!("{} (Ctrl+S)", tr("Save"))).clicked() {
                    app.save(false);
                }
        });
    });
}

// ------------------------------------------------------------------ toolbar

fn toolbar(app: &mut App, ui: &mut egui::Ui) {
    let screen = ui.ctx().content_rect();
    if app.prefs.touch && screen.width() > screen.height() && screen.width() <= 1100.0 {
        touch_toolbar(app, ui);
        return;
    }
    let labels = app.prefs.toolbar_labels;
    egui::Panel::left("toolbar").resizable(false).exact_size(if labels { 178.0 } else { 52.0 }).show(ui, |ui| {
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.add_space(4.0);
            if app.mode == Mode::Sculpt {
                crate::sculpt_tool::toolbar(app, ui);
                return;
            }
            if app.mode == Mode::Paint {
                crate::paint_tool::toolbar(app, ui);
                return;
            }
            let big = egui::vec2(ui.available_width(), if app.prefs.touch { 48.0 } else { 30.0 });
            let tool_btn = |ui: &mut egui::Ui, app: &mut App, t: Tool, icon: &str, name: &str, key: &str| {
                let text = if labels { format!("{icon}  {}", tr(name)) } else { icon.to_string() };
                let r = ui.add_sized(big, egui::Button::selectable(app.tool == t, RichText::new(text).size(15.0)));
                if r.on_hover_text(format!("{} ({key})", tr(name))).clicked() {
                    app.tool = t;
                }
            };
            if labels {
                ui.label(RichText::new(tr("Tools")).weak());
            }
            tool_btn(ui, app, Tool::Select, "⬚", "Select Box", "W");
            tool_btn(ui, app, Tool::Move, "✥", "Move", "G");
            tool_btn(ui, app, Tool::Rotate, "⟳", "Rotate", "R");
            tool_btn(ui, app, Tool::Scale, "⇲", "Scale", "S");
            ui.separator();
            let add_text = if labels { format!("➕  {}", tr("Add")) } else { "➕".into() };
            ui.menu_button(RichText::new(add_text).size(15.0).color(Color32::from_rgb(120, 200, 120)), |ui| add_menu_items(ui, app))
                .response
                .on_hover_text(format!("{} (Shift+A)", tr("Add an object")));
            ui.separator();
            let arm_edit = app.mode == Mode::Edit && app.active_object().is_some_and(|o| o.armature().is_some());
            let acts: &[Act] = if app.mode == Mode::Pose {
                &[Act::InsertKey, Act::AddIk, Act::ClearRotation, Act::TogglePose, Act::RenderImage]
            } else if arm_edit {
                &[Act::AddBone, Act::ExtrudeBone, Act::ParentBone, Act::Delete, Act::ToggleEdit]
            } else if app.mode == Mode::Edit {
                &[
                    Act::Extrude,
                    Act::Inset,
                    Act::Bevel,
                    Act::LoopCut,
                    Act::Knife,
                    Act::Connect,
                    Act::Dissolve,
                    Act::Fill,
                    Act::FillHoles,
                    Act::BridgeEdgeLoops,
                    Act::SelectEdgeLoop,
                    Act::SelectEdgeRing,
                    Act::Subdivide,
                    Act::SubdivideSmooth,
                    Act::MergeCenter,
                    Act::FlipNormals,
                    Act::Delete,
                    Act::ToggleEdit,
                ]
            } else {
                &[Act::Duplicate, Act::Delete, Act::Group, Act::Ungroup, Act::InsertKey, Act::ShadeSmooth, Act::ToggleEdit, Act::TogglePose, Act::RenderImage]

            };
            for a in acts {
                let en = a.enabled(app);
                let text = if labels { format!("{}  {}", a.icon(), tr(a.label())) } else { a.icon().to_string() };
                let tip = match a.shortcut_text() {
                    s if s.is_empty() => tr(a.label()).to_string(),
                    s => format!("{} ({s})", tr(a.label())),
                };
                if ui.add_enabled(en, egui::Button::new(text).min_size(big)).on_hover_text(tip).clicked() {
                    a.run(app, ui.ctx());
                }
            }
            ui.add_space(8.0);
            let t = if labels { "«" } else { "»" };
            if ui.small_button(t).on_hover_text(tr("Show or hide button names")).clicked() {
                app.prefs.toolbar_labels = !labels;
            }
        });
    });
}

/// A labeled action strip leaves the width of a landscape phone for the scene.
fn touch_toolbar(app: &mut App, ui: &mut egui::Ui) {
    egui::Panel::bottom("touch_toolbar").resizable(false).show(ui, |ui| {
        let button_size = app.prefs.touch_button_size;
        ui.spacing_mut().interact_size.y = button_size;
        egui::ScrollArea::horizontal().id_salt("touch_actions").show(ui, |ui| {
            ui.horizontal(|ui| {
                if app.mode == Mode::Paint {
                    for action in [Act::PaintDraw, Act::PaintErase, Act::PaintBlur, Act::PaintClone, Act::PaintFill, Act::UvEditor, Act::TogglePaintTexture] {
                        act_button(ui, app, action, false);
                    }
                    return;
                }
                if app.mode == Mode::Sculpt {
                    ui.menu_button(tr("Sculpt Settings"), |ui| {
                        ui.set_width(240.0);
                        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| crate::sculpt_tool::toolbar(app, ui));
                    });
                    for action in [Act::SculptDraw, Act::SculptSmooth, Act::SculptGrab, Act::SculptInflate, Act::SculptFlatten, Act::SculptMask, Act::ToggleSculpt] {
                        act_button(ui, app, action, false);
                    }
                    return;
                }
                for (tool, icon, name) in [
                    (Tool::Select, "⬜", "Select Box"),
                    (Tool::Move, "✥", "Move"),
                    (Tool::Rotate, "⟳", "Rotate"),
                    (Tool::Scale, "⇲", "Scale"),
                ] {
                    let text = format!("{icon}  {}", tr(name));
                    if ui.add(egui::Button::selectable(app.tool == tool, text)
                        .min_size(egui::vec2(88.0, button_size))).clicked() {
                        app.tool = tool;
                    }
                }
                ui.separator();
                ui.menu_button(format!("➕  {}", tr("Add")), |ui| add_menu_items(ui, app));
                let arm_edit = app.mode == Mode::Edit && app.active_armature_id().is_some();
                let acts: &[Act] = if app.mode == Mode::Pose {
                    &[Act::InsertKey, Act::DeleteKey, Act::AddIk, Act::ClearRotation, Act::TogglePose]
                } else if arm_edit {
                    &[Act::AddBone, Act::ExtrudeBone, Act::ParentBone, Act::Delete, Act::ToggleEdit]
                } else if app.mode == Mode::Edit {
                    &[
                        Act::Extrude,
                        Act::Inset,
                        Act::Bevel,
                        Act::LoopCut,
                        Act::Knife,
                        Act::Connect,
                        Act::Dissolve,
                        Act::Fill,
                        Act::FillHoles,
                        Act::BridgeEdgeLoops,
                        Act::SelectEdgeLoop,
                        Act::SelectEdgeRing,
                        Act::Subdivide,
                        Act::SubdivideSmooth,
                        Act::MergeCenter,
                        Act::FlipNormals,
                        Act::Rip,
                        Act::SeparateSelection,
                        Act::SlideVertex,
                        Act::ToggleProportional,
                        Act::Delete,
                        Act::ToggleEdit,
                    ]
                } else {
                    &[Act::Duplicate, Act::Delete, Act::Group, Act::Ungroup, Act::InsertKey, Act::ShadeSmooth,
                      Act::ToggleEdit, Act::TogglePose, Act::RenderImage]

                };
                for action in acts {
                    act_button(ui, app, *action, false);
                }
            });
        });
        if cfg!(target_os = "android") {
            ui.add_space(12.0);
        }
    });
}

// ------------------------------------------------------------------ sidebar

fn sidebar(app: &mut App, ui: &mut egui::Ui) {
    egui::Panel::right("sidebar").resizable(true).default_size(310.0).min_size(240.0).show(ui, |ui| {
        let h = ui.available_height();
        egui::Panel::top("outliner").resizable(true).default_size(h * 0.38).min_size(80.0).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("☰ {}", tr("Scene Objects"))).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.menu_button("➕", |ui| add_menu_items(ui, app)).response.on_hover_text(tr("Add an object"));
                });
            });
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| outliner(app, ui));
        });
        properties(app, ui);
    });
}

fn outliner(app: &mut App, ui: &mut egui::Ui) {
    crate::ui_outliner::outliner(app, ui);
}

pub(crate) fn keyed_button(ui: &mut egui::Ui, o: &Object, props: &[&str], frame: f32) -> bool {
    let has = props.iter().any(|p| o.action.curves.contains_key(*p));
    let on_frame = props.iter().any(|p| o.action.curves.get(*p).is_some_and(|c| c.keys.iter().any(|k| (k.frame - frame).abs() < 0.5)));
    let (sym, col) = if on_frame {
        ("◆", KEYED)
    } else if has {
        ("◇", KEYED)
    } else {
        ("◇", Color32::GRAY)
    };
    ui.add(egui::Button::new(RichText::new(sym).color(col)).frame(false))
        .on_hover_text(tr("Insert a keyframe for this property on the current frame"))
        .clicked()
}

pub(crate) fn vec3_row(ui: &mut egui::Ui, label: &str, v: &mut Vec3, speed: f32, suffix: &str) -> bool {
    let mut changed = false;
    ui.label(tr(label));
    ui.horizontal(|ui| {
        for (i, axis) in ["X", "Y", "Z"].iter().enumerate() {
            let col = [Color32::from_rgb(235, 90, 100), Color32::from_rgb(140, 200, 60), Color32::from_rgb(90, 150, 245)][i];
            ui.label(RichText::new(*axis).color(col).strong());
            changed |= ui.add(egui::DragValue::new(&mut v[i]).speed(speed).max_decimals(3).suffix(suffix)).changed();
        }
    });
    changed
}

fn properties(app: &mut App, ui: &mut egui::Ui) {
    let data_icon = match app.active_object().map(|o| &o.kind) {
        Some(ObjKind::Light(_)) => "💡",
        Some(ObjKind::Camera(_)) => "🎥",
        Some(ObjKind::Armature(_)) => "☠",
        Some(ObjKind::Curve(_)) => "∿",
        Some(ObjKind::Text(_)) => "¶",
        Some(ObjKind::Emitter(_)) => "◎",
        Some(ObjKind::Lattice(_)) => "▦",
        Some(ObjKind::Meta(_)) => "◍",
        _ => "▲",
    };
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        for (t, icon, name) in [
            (PropsTab::Object, "▣", "Object"),
            (PropsTab::Modifiers, "🔧", "Modifiers"),
            (PropsTab::Constraints, "⊡", "Constraints"),
            (PropsTab::Material, "●", "Material"),
            (PropsTab::Data, data_icon, "Data"),
            (PropsTab::Scene, "🎬", "Scene"),
            (PropsTab::Render, "📷", "Render"),
        ] {
            ui.selectable_value(&mut app.ui_state.props_tab, t, icon).on_hover_text(tr(name));
        }
    });
    ui.separator();
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match app.ui_state.props_tab {
        PropsTab::Scene => scene_props(app, ui),
        PropsTab::Render => render_props(app, ui),
        tab => {
            let Some(id) = app.active() else {
                ui.label(RichText::new(tr("Select an object to see its properties.")).weak());
                return;
            };
            match tab {
                PropsTab::Object => { crate::ui_attachments::props(app, ui, id); object_props(app, ui, id); crate::ui_nla::props(app, ui, id); },
                PropsTab::Modifiers => modifier_props(app, ui, id),
                PropsTab::Constraints => crate::ui_constraints::constraint_props(app, ui, id),
                PropsTab::Material => material_props(app, ui, id),
                _ => data_props(app, ui, id),
            }
        }
    });
}

fn object_props(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    crate::ui_material::opacity_ui(app, ui, id);
    let frame = app.frame.round();
    let Some(o) = app.scene.get(id).cloned() else { return };
    ui.heading(format!("{} {}", o.icon(), o.name));
    ui.label(RichText::new(tr(o.kind_name())).weak());
    ui.add_space(6.0);
    let mut obj = o.clone();
    ui.checkbox(&mut obj.cast_shadow,tr("Cast shadows"));
    ui.checkbox(&mut obj.receive_shadow,tr("Receive shadows"));
    let mut key: Option<&[&str]> = None;
    egui::Grid::new("xf").num_columns(2).spacing([4.0, 6.0]).show(ui, |ui| {
        ui.vertical(|ui| {
            let r = vec3_row(ui, "Location", &mut obj.location, 0.05, " m");
            let _ = r;
        });
        if keyed_button(ui, &o, &KEY_LOC, frame) {
            key = Some(&KEY_LOC);
        }
        ui.end_row();
        ui.vertical(|ui| {
            vec3_row(ui, "Rotation", &mut obj.rotation, 1.0, "°");
        });
        if keyed_button(ui, &o, &KEY_ROT, frame) {
            key = Some(&KEY_ROT);
        }
        ui.end_row();
        ui.vertical(|ui| {
            vec3_row(ui, "Scale", &mut obj.scale, 0.01, "");
        });
        if keyed_button(ui, &o, &KEY_SCALE, frame) {
            key = Some(&KEY_SCALE);
        }
        ui.end_row();
    });
    if obj != o {
        if let Some(t) = app.scene.get_mut(id) {
            t.location = obj.location;
            t.rotation = obj.rotation;
            t.scale = obj.scale;
        }
        app.label("Transform");
        if app.auto_key {
            app.key_property(id, &KEY_LOC);
            app.key_property(id, &KEY_ROT);
            app.key_property(id, &KEY_SCALE);
        }
    }
    if let Some(k) = key {
        app.key_property(id, k);
    }
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        if ui.button(format!("◆ {}", tr("Insert Keyframe"))).on_hover_text("I").clicked() {
            app.insert_key();
        }
        if ui.button(format!("⟲ {}", tr("Reset"))).on_hover_text(tr("Clear location, rotation and scale")).clicked() {
            if let Some(t) = app.scene.get_mut(id) {
                t.location = Vec3::ZERO;
                t.rotation = Vec3::ZERO;
                t.scale = Vec3::ONE;
            }
            app.label("Reset Transform");
        }
    });
    ui.separator();
    // Parent.
    let parent_name = o.parent.and_then(|p| app.scene.get(p)).map(|p| p.name.clone()).unwrap_or_else(|| tr("None").to_string());
    let mut new_parent: Option<Option<ObjId>> = None;
    ui.horizontal(|ui| {
        ui.label(tr("Parent"));
        egui::ComboBox::from_id_salt("parent").selected_text(parent_name).show_ui(ui, |ui| {
            if ui.selectable_label(o.parent.is_none(), tr("None")).clicked() {
                new_parent = Some(None);
            }
            for c in &app.scene.objects {
                if c.id != id && !app.scene.is_ancestor(id, c.id) && ui.selectable_label(o.parent == Some(c.id), &c.name).clicked() {
                    new_parent = Some(Some(c.id));
                }
            }
        });
    });
    if let Some(p) = new_parent {
        app.scene.set_parent(id, p);
        app.label("Parent");
    }
    let mut vis = (o.visible, o.render, o.locked);
    ui.horizontal(|ui| {
        ui.checkbox(&mut vis.0, tr("Visible"));
        ui.checkbox(&mut vis.1, tr("In renders"));
        ui.checkbox(&mut vis.2, tr("Locked"));
    });
    if vis != (o.visible, o.render, o.locked) {
        if let Some(t) = app.scene.get_mut(id) {
            (t.visible, t.render, t.locked) = vis;
        }
        app.label("Visibility");
    }
    if !o.action.is_empty() {
        ui.separator();
        ui.label(RichText::new(format!("◆ {}: {}", tr("Animated properties"), o.action.curves.len())).color(KEYED));
        let mut interp = None;
        ui.horizontal(|ui| {
            ui.label(tr("Set all keys to"));
            egui::ComboBox::from_id_salt("interp_all").selected_text("…").show_ui(ui, |ui| {
                for i in Interp::ALL {
                    if ui.button(tr(i.name())).clicked() {
                        interp = Some(i);
                    }
                }
            });
        });
        if let Some(i) = interp {
            if let Some(t) = app.scene.get_mut(id) {
                t.action.set_interp_all(i);
            }
            app.label("Interpolation");
        }
    }
    crate::ui_fx::physics_props(app, ui, id);
    crate::ui_sim::mesh_props(app, ui, id);
    crate::ui_sim::secondary_props(app, ui, id);
    crate::ui_cinema::cinema_props(app, ui, id);
    ui.separator();
    ui.horizontal(|ui| {
        if ui.button(format!("⊡ {}: {}", tr("Constraints"), o.constraints.len())).clicked() {
            app.ui_state.props_tab = PropsTab::Constraints;
        }
        if ui.button(format!("f(x) {}: {}", tr("Drivers"), o.drivers.len())).clicked() {
            app.ui_state.props_tab = PropsTab::Constraints;
        }
    });
}

fn modifier_axis(ui: &mut egui::Ui, axis: &mut usize) {
    ui.horizontal(|ui| { for (i, name) in ["X", "Y", "Z"].iter().enumerate() { ui.selectable_value(axis, i, *name); } });
}

fn modifier_target(app: &App, ui: &mut egui::Ui, owner: ObjId, index: usize, target: &mut Option<ObjId>) {
    let label = target.and_then(|id| app.scene.get(id)).map(|o| o.name.clone()).unwrap_or_else(|| tr("None").to_string());
    egui::ComboBox::from_id_salt(("modifier_target", index)).selected_text(label).show_ui(ui, |ui| {
        ui.selectable_value(target, None, tr("None"));
        for o in &app.scene.objects { if o.id != owner && o.mesh().is_some() { ui.selectable_value(target, Some(o.id), &o.name); } }
    });
}

/// Drop-down to pick the object a modifier works with.
fn target_combo(ui: &mut egui::Ui, salt: (&str, usize), target: &mut Option<ObjId>, choices: &[&(ObjId, String, bool)]) {
    let name = target.and_then(|t| choices.iter().find(|c| c.0 == t)).map(|c| c.1.clone()).unwrap_or_else(|| tr("(none)").to_string());
    ui.horizontal(|ui| {
        ui.label(tr("Object"));
        egui::ComboBox::from_id_salt(salt).selected_text(name).show_ui(ui, |ui| {
            ui.selectable_value(target, None, tr("(none)"));
            for c in choices {
                ui.selectable_value(target, Some(c.0), &c.1);
            }
        });
    });
}

fn modifier_props(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    let Some(o) = app.scene.get(id) else { return };
    if !o.has_surface() {
        ui.label(RichText::new(tr("Modifiers work on mesh, curve and text objects.")).weak());
        return;
    }
    // Curves and text keep their stack live; only meshes bake one modifier.
    let can_apply = o.mesh().is_some();
    let mut mods = o.modifiers.clone();
    let mut reduction = o.reduction * 100.0;
    let original_tris = o.mesh().unwrap().tri_count();
    ui.label(format!("{}: {}", tr("Original triangles"), original_tris));
    let reduction_changed = ui.add(egui::Slider::new(&mut reduction, 0.0..=95.0).text(tr("Reduce polygons")).suffix(" %")).changed();
    if reduction_changed {
        app.scene.get_mut(id).unwrap().reduction = reduction / 100.0;
        app.label("Reduce polygons");
    }
    if let Some((mesh, _)) = app.eval(id) {
        ui.label(format!("{}: {}", tr("Result triangles"), mesh.tri_count()));
    }
    ui.label(tr("0% restores the original mesh"));
    ui.menu_button(RichText::new(format!("➕ {}", tr("Add Modifier"))).strong(), |ui| {
        const GROUPS: [(&str, &[&str]); 2] = [
            ("Generate", &["Subdivision Surface", "Mirror", "Array", "Solidify", "Screw", "Wireframe", "Skin", "Bevel", "Triangulate", "Boolean", "Decimate", "Weld"]),
            ("Deform", &["Smooth", "Displace", "Wave", "Twist", "Bend", "Taper", "Lattice", "Shrinkwrap", "Hook", "Cast", "Curve"]),
        ];
        for (group, names) in GROUPS {
            ui.menu_button(tr(group), |ui| {
                for name in names {
                    let Some(index) = ModKind::TEMPLATES.iter().position(|t| t.0 == *name) else { continue };
                    if ui.button(tr(name)).clicked() {
                        Act::AddModifier(index).run(app, ui.ctx());
                        mods = app.scene.get(id).unwrap().modifiers.clone();
                        ui.close();
                    }
                }
            });
        }
    });
    let cands: Vec<(ObjId, String, bool)> = app
        .scene
        .objects
        .iter()
        .filter(|c| c.id != id)
        .map(|c| (c.id, format!("{} {}", c.icon(), c.name), matches!(c.kind, ObjKind::Mesh(_))))
        .collect();
    if mods.is_empty() {
        ui.label(RichText::new(tr("Modifiers change the shape without destroying it: try Subdivision Surface or Mirror.")).weak());
    }
    let mut remove = None;
    let mut swap = None;
    let mut open_nodes = false;
    let mut apply = None;
    let n = mods.len();
    for (i, m) in mods.iter_mut().enumerate() {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut m.enabled, "").on_hover_text(tr("Enable"));
                ui.label(RichText::new(tr(m.kind.name())).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("🗑").on_hover_text(tr("Remove")).clicked() {
                        remove = Some(i);
                    }
                    if ui.add_enabled(i + 1 < n, egui::Button::new("⏷").small()).on_hover_text(tr("Move down")).clicked() {
                        swap = Some((i, i + 1));
                    }
                    if ui.add_enabled(i > 0, egui::Button::new("⏶").small()).on_hover_text(tr("Move up")).clicked() {
                        swap = Some((i, i - 1));
                    }
                    if can_apply && ui.small_button(tr("Apply")).on_hover_text(tr("Make this change permanent")).clicked() {
                        apply = Some(i);
                    }
                });
            });
            match &mut m.kind {
                ModKind::Subdivision { levels } => {
                    ui.add(egui::Slider::new(levels, 0..=4).text(tr("Levels")));
                }
                ModKind::Mirror { axis, merge } => {
                    ui.horizontal(|ui| {
                        ui.label(tr("Axis"));
                        ui.toggle_value(&mut axis[0], "X");
                        ui.toggle_value(&mut axis[1], "Y");
                        ui.toggle_value(&mut axis[2], "Z");
                        ui.checkbox(merge, tr("Merge center"));
                    });
                }
                ModKind::Array { count, offset } => {
                    ui.add(egui::Slider::new(count, 1..=50).text(tr("Count")));
                    vec3_row(ui, "Offset", offset, 0.05, " m");
                }
                ModKind::Solidify { thickness } => {
                    ui.add(egui::Slider::new(thickness, -1.0..=1.0).text(tr("Thickness")));
                }
                ModKind::Smooth { factor, iterations } => {
                    ui.add(egui::Slider::new(factor, 0.0..=1.0).text(tr("Factor")));
                    ui.add(egui::Slider::new(iterations, 1..=30).text(tr("Repeat")));
                }
                ModKind::Displace { strength, scale, seed } => {
                    ui.add(egui::Slider::new(strength, -2.0..=2.0).text(tr("Strength")));
                    ui.add(egui::Slider::new(scale, 0.1..=10.0).text(tr("Noise size")));
                    ui.add(egui::DragValue::new(seed).prefix(format!("{} ", tr("Seed"))));
                }
                ModKind::Wave { height, width, speed } => {
                    ui.add(egui::Slider::new(height, 0.0..=2.0).text(tr("Height")));
                    ui.add(egui::Slider::new(width, 0.1..=10.0).text(tr("Width")));
                    ui.add(egui::Slider::new(speed, -2.0..=2.0).text(tr("Speed")));
                }
                ModKind::Twist { angle_deg } => {
                    ui.add(egui::Slider::new(angle_deg, -720.0..=720.0).text(tr("Angle")).suffix("°"));
                }
                ModKind::Bend { axis, angle_deg } => {
                    modifier_axis(ui, axis);
                    ui.add(egui::Slider::new(angle_deg, -360.0..=360.0).text(tr("Angle")).suffix("°"));
                }
                ModKind::Taper { axis, factor } => {
                    modifier_axis(ui, axis);
                    ui.add(egui::Slider::new(factor, -1.0..=3.0).text(tr("Factor")));
                }
                ModKind::Weld { distance } => { ui.add(egui::Slider::new(distance, 0.00001..=1.0).logarithmic(true).text(tr("Distance"))); }
                ModKind::Decimate { ratio } => { ui.add(egui::Slider::new(ratio, 0.01..=1.0).text(tr("Ratio"))); }
                ModKind::Boolean { target, op } => {
                    egui::ComboBox::from_id_salt(("boolean_op", i)).selected_text(tr(op.name())).show_ui(ui, |ui| {
                        for value in atlas_core::csg::BooleanOp::ALL { ui.selectable_value(op, value, tr(value.name())); }
                    });
                    modifier_target(app, ui, id, i, target);
                }
                ModKind::Curve { target, axis } => {
                    modifier_axis(ui, axis);
                    modifier_target(app, ui, id, i, target);
                    ui.label(tr("Path follows target vertices in order; no target uses the default curve."));
                }
                ModKind::Triangulate => {}
                ModKind::Lattice { target, strength } => {
                    let lattices: Vec<_> = cands.iter().filter(|c| app.scene.get(c.0).is_some_and(|o| matches!(o.kind, ObjKind::Lattice(_)))).collect();
                    target_combo(ui, ("lat", i), target, &lattices);
                    if target.is_none() {
                        ui.label(RichText::new(tr("Add a lattice with Add > Lattice, then pick it here.")).weak());
                    }
                    ui.add(egui::Slider::new(strength, 0.0..=1.0).text(tr("Strength")));
                }
                ModKind::Shrinkwrap { target, mode, offset } => {
                    let meshes: Vec<_> = cands.iter().filter(|c| c.2).collect();
                    target_combo(ui, ("shr", i), target, &meshes);
                    ui.horizontal(|ui| {
                        ui.selectable_value(mode, ShrinkMode::Nearest, tr("Nearest surface")).on_hover_text(tr("Move each point to the closest spot of the target"));
                        ui.selectable_value(mode, ShrinkMode::Project, tr("Project")).on_hover_text(tr("Move each point along its normal until it hits the target"));
                    });
                    ui.add(egui::Slider::new(offset, -2.0..=2.0).text(tr("Offset")));
                }
                ModKind::Hook { target, rest, radius, strength } => {
                    let before = *target;
                    target_combo(ui, ("hook", i), target, &cands.iter().collect::<Vec<_>>());
                    if *target != before {
                        *rest = target.map(|t| app.scene.world_matrix(t));
                    }
                    if target.is_none() {
                        ui.label(RichText::new(tr("Pick an empty and move it to pull the points near it.")).weak());
                    } else if ui.button(tr("Reset hook position")).on_hover_text(tr("Use the current place of the target as the rest position")).clicked() {
                        *rest = target.map(|t| app.scene.world_matrix(t));
                    }
                    ui.add(egui::Slider::new(radius, 0.0..=10.0).text(tr("Radius"))).on_hover_text(tr("0 = every point"));
                    ui.add(egui::Slider::new(strength, 0.0..=1.0).text(tr("Strength")));
                }
                ModKind::Cast { shape, factor, radius } => {
                    ui.horizontal(|ui| {
                        ui.selectable_value(shape, CastShape::Sphere, tr("Sphere"));
                        ui.selectable_value(shape, CastShape::Cylinder, tr("Cylinder"));
                        ui.selectable_value(shape, CastShape::Cube, tr("Cube"));
                    });
                    ui.add(egui::Slider::new(factor, -1.0..=2.0).text(tr("Factor")));
                    ui.add(egui::Slider::new(radius, 0.0..=10.0).text(tr("Radius"))).on_hover_text(tr("0 = automatic"));
                }
                ModKind::Screw { angle_deg, offset, steps, iterations } => {
                    ui.add(egui::Slider::new(angle_deg, -720.0..=720.0).text(tr("Angle")).suffix("°"));
                    ui.add(egui::Slider::new(offset, -5.0..=5.0).text(tr("Screw")));
                    ui.add(egui::Slider::new(steps, 3..=64).text(tr("Steps")));
                    ui.add(egui::Slider::new(iterations, 1..=8).text(tr("Turns")));
                }
                ModKind::Wireframe { thickness, depth } => {
                    ui.add(egui::Slider::new(thickness, 0.001..=1.0).logarithmic(true).text(tr("Thickness")));
                    ui.add(egui::Slider::new(depth, 0.0..=1.0).text(tr("Depth")));
                }
                ModKind::Skin { radius } => {
                    ui.add(egui::Slider::new(radius, 0.01..=1.0).logarithmic(true).text(tr("Radius")));
                }
                ModKind::Bevel { width } => {
                    ui.add(egui::Slider::new(width, 0.0..=1.0).text(tr("Width")));
                }
                ModKind::Nodes { graph } => {
                    ui.label(RichText::new(format!("{} {} · {} {}", graph.nodes.len(), tr("nodes"), graph.links.len(), tr("links"))).weak());
                    if ui.button(format!("🕸 {}", tr("Edit Nodes"))).clicked() { open_nodes = true; }
                }
            }
        });
    }
    if let Some(i) = remove {
        mods.remove(i);
    }
    if open_nodes { crate::ui_nodes::open_geometry(app); }
    if let Some((a, b)) = swap {
        mods.swap(a, b);
    }
    let mut baked = None;
    if let Some(i) = apply {
        baked = app.scene.evaluate_modifiers(id, &mods[..=i], app.frame);
        mods.drain(..=i);
    }
    let o = app.scene.get_mut(id).unwrap();
    if let Some(m) = baked {
        o.kind = ObjKind::Mesh(atlas_core::mesh::MeshRef::new(m));
        o.modifiers = mods;
        o.reduction = 0.0;
        app.label("Apply Modifier");
    } else if o.modifiers != mods {
        o.modifiers = mods;
        app.label("Modifier");
    }
}

fn material_props(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    let Some(o) = app.scene.get(id).cloned() else { return };
    if !o.has_surface() {
        ui.label(RichText::new(tr("Materials work on mesh, curve and text objects.")).weak());
        return;
    }
    ui.horizontal_wrapped(|ui| {
        if ui.button(tr("Material Editor")).clicked() { crate::actions::Act::MaterialEditor.run(app, ui.ctx()); }
        if ui.button(format!("🕸 {}", tr("Node Editor"))).clicked() { crate::actions::Act::NodeEditor.run(app, ui.ctx()); }
    });
    let mut m = o.material.clone();
    let frame = app.frame.round();
    if app.shading != Shading::Material {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(tr("Tip: switch to Material Preview to see lights and shine.")).weak());
            if ui.small_button("🌕").clicked() {
                app.shading = Shading::Material;
            }
        });
    }
    ui.label(RichText::new(tr("Presets")).weak());
    ui.horizontal_wrapped(|ui| {
        let presets: [(&str, [f32; 4], f32, f32, f32); 8] = [
            ("Plastic", [0.8, 0.1, 0.1, 1.0], 0.0, 0.35, 0.0),
            ("Clay", [0.65, 0.55, 0.48, 1.0], 0.0, 0.9, 0.0),
            ("Metal", [0.75, 0.75, 0.78, 1.0], 1.0, 0.25, 0.0),
            ("Gold", [1.0, 0.71, 0.29, 1.0], 1.0, 0.2, 0.0),
            ("Rubber", [0.05, 0.05, 0.05, 1.0], 0.0, 0.95, 0.0),
            ("Glass", [0.75, 0.9, 1.0, 0.25], 0.0, 0.05, 0.0),
            ("Glow", [0.2, 0.8, 1.0, 1.0], 0.0, 0.5, 3.0),
            ("Mirror", [0.95, 0.95, 0.95, 1.0], 1.0, 0.03, 0.0),
        ];
        for (name, c, metal, rough, emit) in presets {
            let col = Color32::from_rgb((c[0].powf(1.0 / 2.2) * 255.0) as u8, (c[1].powf(1.0 / 2.2) * 255.0) as u8, (c[2].powf(1.0 / 2.2) * 255.0) as u8);
            if ui.add(egui::Button::new(RichText::new(tr(name)).color(if c[0] + c[1] + c[2] > 1.5 { Color32::BLACK } else { Color32::WHITE })).fill(col)).clicked() {
                m.base_color = c;
                m.metallic = metal;
                m.roughness = rough;
                m.emission = emit;
            }
        }
    });
    ui.add_space(6.0);
    egui::Grid::new("mat").num_columns(3).spacing([8.0, 6.0]).show(ui, |ui| {
        ui.label(tr("Base Color"));
        ui.color_edit_button_rgba_unmultiplied(&mut m.base_color);
        if keyed_button(ui, &o, &KEY_COLOR, frame) {
            app.key_property(id, &KEY_COLOR);
        }
        ui.end_row();
        ui.label(tr("Opacity"));
        ui.add(egui::Slider::new(&mut m.base_color[3], 0.0..=1.0));
        ui.end_row();
        ui.label(tr("Metallic"));
        ui.add(egui::Slider::new(&mut m.metallic, 0.0..=1.0));
        ui.end_row();
        ui.label(tr("Roughness"));
        ui.add(egui::Slider::new(&mut m.roughness, 0.0..=1.0));
        ui.end_row();
        ui.label(tr("Emission"));
        ui.add(egui::Slider::new(&mut m.emission, 0.0..=20.0).logarithmic(true));
        if keyed_button(ui, &o, &["emission"], frame) {
            app.key_property(id, &["emission"]);
        }
        ui.end_row();
        ui.label(tr("Toon shading"));
        ui.checkbox(&mut m.toon, "");
        ui.end_row();
    });
    crate::ui_material::toon_controls(ui, &mut m);
    crate::ui_uv::material_textures_ui(app, ui, &mut m);
    if m != o.material {
        let sel = app.selection.clone();
        if let Some(t) = app.scene.get_mut(id) {
            t.material = m.clone();
        }
        app.label("Material");
        let _ = sel;
    }
    if app.selection.len() > 1 && ui.button(tr("Copy material to selected")).clicked() {
        for s in app.selection.clone() {
            if let Some(t) = app.scene.get_mut(s) {
                t.material = m.clone();
            }
        }
        app.label("Copy Material");
    }
}

fn data_props(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    let Some(o) = app.scene.get(id).cloned() else { return };
    match &o.kind {
        ObjKind::CollectionInstance(name) => {
            ui.heading(tr("Collection Instance"));
            ui.label(format!("{}: {name}", tr("Collection")));
            let n = app.scene.collection(name).map(|_| app.scene.instance_items(id).len()).unwrap_or(0);
            ui.label(format!("{}: {n}", tr("Objects")));
        }
        ObjKind::Mesh(m) => {
            let m = m.get();
            ui.heading(tr("Mesh"));
            ui.label(format!("{}: {}", tr("Vertices"), m.verts.len()));
            ui.label(format!("{}: {}", tr("Faces"), m.faces.len()));
            ui.label(format!("{}: {}", tr("Triangles"), m.tri_count()));
            let mut smooth = m.smooth;
            if ui.checkbox(&mut smooth, tr("Smooth shading")).changed() {
                app.set_smooth(smooth);
            }
            if crate::ui_world::has_settings(app) {
                ui.add_space(6.0);
                let on = app.ui_state.geo_open;
                if ui.selectable_label(on, format!("⚙ {}", tr("Geometry settings"))).on_hover_text(tr("Size, segments, deformation and topology")).clicked() {
                    app.ui_state.geo_open = !on;
                }
            }
            ui.add_space(6.0);
            if ui.button(format!("✏ {}", tr("Edit this mesh"))).on_hover_text("Tab").clicked() && app.mode == Mode::Object {
                app.toggle_edit();
            }
            crate::ui_rig::mesh_rig_panel(app, ui, id);
            if app.mode == Mode::Edit && app.active() == Some(id) {
                crate::mesh_tools::group_panel(app, ui);
            }
        }
        ObjKind::Light(l) => {
            let mut l2 = l.clone();
            ui.heading(tr("Light"));
            ui.horizontal(|ui| {
                for (k, n) in [(LightKind::Point, "Point"), (LightKind::Sun, "Sun"), (LightKind::Spot, "Spot")] {
                    ui.selectable_value(&mut l2.kind, k, tr(n));
                }
            });
            egui::Grid::new("light").num_columns(3).show(ui, |ui| {
                ui.label(tr("Color"));
                ui.color_edit_button_rgb(&mut l2.color);
                ui.end_row();
                ui.label(if l2.kind == LightKind::Sun { tr("Strength") } else { tr("Power (W)") });
                let max = if l2.kind == LightKind::Sun { 20.0 } else { 10000.0 };
                ui.add(egui::Slider::new(&mut l2.power, 0.0..=max).logarithmic(true));
                if keyed_button(ui, &o, &["power"], app.frame.round()) {
                    app.key_property(id, &["power"]);
                }
                ui.end_row();
                if l2.kind == LightKind::Spot {
                    ui.label(tr("Spot size"));
                    ui.add(egui::Slider::new(&mut l2.spot_angle, 1.0..=180.0).suffix("°"));
                    ui.end_row();
                }
            });
            if &l2 != l {
                if let Some(t) = app.scene.get_mut(id) {
                    t.kind = ObjKind::Light(l2);
                }
                app.label("Light");
            }
            crate::ui_cinema::light_fx_props(app, ui, id);
            if app.shading != Shading::Material {
                ui.label(RichText::new(tr("Lights are visible in Material Preview (🌕) and renders.")).weak());
            }
        }
        ObjKind::Camera(c) => {
            let mut c2 = c.clone();
            ui.heading(tr("Camera"));
            egui::Grid::new("cam").num_columns(3).show(ui, |ui| {
                ui.label(tr("Field of view"));
                ui.add(egui::Slider::new(&mut c2.fov_deg, 5.0..=150.0).suffix("°"));
                if keyed_button(ui, &o, &["fov"], app.frame.round()) {
                    app.key_property(id, &["fov"]);
                }
                ui.end_row();
                ui.label(tr("Clip start"));
                ui.add(egui::DragValue::new(&mut c2.near).speed(0.01).range(0.001..=10.0));
                ui.end_row();
                ui.label(tr("Clip end"));
                ui.add(egui::DragValue::new(&mut c2.far).speed(1.0).range(1.0..=100000.0));
                ui.end_row();
            });
            if &c2 != c {
                if let Some(t) = app.scene.get_mut(id) {
                    t.kind = ObjKind::Camera(c2);
                }
                app.label("Camera");
            }
            crate::ui_look::camera_dof_props(app, ui, id);
            let active = app.scene.active_camera == Some(id);
            ui.horizontal(|ui| {
                if ui.add_enabled(!active, egui::Button::new(format!("🎥 {}", tr("Set Active Camera")))).clicked() {
                    app.set_active_camera();
                }
                if ui.button(format!("👁 {}", tr("Look through"))).clicked() {
                    app.scene.active_camera = Some(id);
                    app.camera_view = true;
                }
            });
            if ui.button(tr("Camera to current view")).on_hover_text(tr("Move this camera to where you are looking from")).clicked() {
                let eye = app.view.eye_pos();
                let world = crate::camera::look_at(eye, app.view.target, app.view.up()).inverse();
                app.scene.set_world_matrix(id, world);
                app.label("Camera to View");
            }
        }
        ObjKind::Empty => {
            ui.label(RichText::new(tr("An empty is a helper: use it as a parent or pivot.")).weak());
            crate::ui_sim::empty_props(app, ui, id);
            crate::ui_sim::secondary_props(app, ui, id);
        }
        ObjKind::Armature(_) => {
            crate::ui_rig::armature_panel(app, ui, id);
        }
        ObjKind::Curve(c) => crate::ui_curve::curve_props(app, ui, id, c),
        ObjKind::Text(t) => crate::ui_curve::text_props(app, ui, id, t),
        ObjKind::Emitter(_) => {
            crate::ui_fx::emitter_props(app, ui, id);
        }
        ObjKind::Lattice(l) => lattice_props(app, ui, id, &o, l),
        ObjKind::Meta(mb) => {
            let mut b = mb.clone();
            ui.heading(tr("Metaball"));
            ui.add(egui::Slider::new(&mut b.radius, 0.05..=5.0).logarithmic(true).text(tr("Radius")));
            ui.add(egui::Slider::new(&mut b.stiffness, 0.1..=4.0).text(tr("Stiffness"))).on_hover_text(tr("Bigger values make the ball grow and fuse more"));
            ui.add(egui::Slider::new(&mut b.resolution, 0.03..=0.5).logarithmic(true).text(tr("Cell size"))).on_hover_text(tr("Smaller = smoother surface, slower"));
            if &b != mb {
                if let Some(t) = app.scene.get_mut(id) {
                    t.kind = ObjKind::Meta(b);
                }
                app.label("Metaball");
            }
            ui.label(RichText::new(tr("Metaballs with the same name (Ball, Ball.001…) fuse into one surface. Add > Metaball again to add more.")).weak());
            ui.add_space(6.0);
            act_button(ui, app, Act::ConvertMetaball, true);
        }
    }
}

fn lattice_props(app: &mut App, ui: &mut egui::Ui, id: ObjId, o: &Object, l: &atlas_core::deform::Lattice) {
    let mut l2 = l.clone();
    ui.heading(tr("Lattice"));
    ui.label(RichText::new(tr("Move the points to deform every mesh that uses this lattice (Modifiers > Lattice). Scale the lattice object to resize it.")).weak());
    let mut res = l.res;
    ui.horizontal(|ui| {
        ui.label(tr("Points"));
        for (a, n) in ["U", "V", "W"].iter().enumerate() {
            ui.label(*n);
            ui.add(egui::DragValue::new(&mut res[a]).range(2..=atlas_core::deform::Lattice::MAX_RES));
        }
    });
    if res != l.res {
        l2.set_res(res);
    }
    let n = l2.points.len();
    if n == 0 {
        return;
    }
    let sel = app.ui_state.lat_pt.min(n - 1);
    let mut sel2 = sel;
    ui.horizontal(|ui| {
        ui.label(tr("Active point"));
        ui.add(egui::Slider::new(&mut sel2, 0..=n - 1));
    });
    app.ui_state.lat_pt = sel2;
    let sel = sel2;
    let mut p = l2.points[sel];
    if vec3_row(ui, "Position", &mut p, 0.01, "") {
        l2.points[sel] = p;
    }
    ui.horizontal_wrapped(|ui| {
        if ui.button(tr("Reset points")).on_hover_text(tr("Back to the undeformed grid")).clicked() {
            l2.reset();
        }
        if ui.button(tr("Bulge")).on_hover_text(tr("Push the outer points away from the centre")).clicked() {
            for i in 0..n {
                let r = l2.rest_of(i);
                l2.points[i] = r * 1.25;
            }
        }
        if ui.button(tr("Taper")).on_hover_text(tr("Make the top narrower than the bottom")).clicked() {
            for i in 0..n {
                let r = l2.rest_of(i);
                let k = 1.0 - 0.6 * (r.z + 0.5);
                l2.points[i] = Vec3::new(r.x * k, r.y * k, r.z);
            }
        }
    });
    let paths = atlas_core::scene::lattice_paths(&l2);
    let keyed = paths.iter().any(|p| o.action.curves.contains_key(p));
    if ui.button(format!("{} {}", if keyed { "◆" } else { "◇" }, tr("Key all points"))).on_hover_text(tr("Insert a keyframe for every point on the current frame")).clicked() {
        let refs: Vec<&str> = paths.iter().map(|s| s.as_str()).collect();
        app.key_property(id, &refs);
    }
    if &l2 != l {
        if let Some(t) = app.scene.get_mut(id) {
            t.kind = ObjKind::Lattice(Box::new(l2));
        }
        app.label("Lattice");
    }
}

fn scene_props(app: &mut App, ui: &mut egui::Ui) {
    let mut s = app.scene.clone();
    ui.heading(tr("Scene"));
    egui::Grid::new("scene").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
        ui.label(tr("Start frame"));
        ui.add(egui::DragValue::new(&mut s.frame_start).range(-10000..=s.frame_end));
        ui.end_row();
        ui.label(tr("End frame"));
        ui.add(egui::DragValue::new(&mut s.frame_end).range(s.frame_start..=100000));
        ui.end_row();
        ui.label(tr("Frame rate"));
        egui::ComboBox::from_id_salt("fps").selected_text(format!("{} fps", s.fps)).show_ui(ui, |ui| {
            for f in [12, 24, 25, 30, 50, 60] {
                ui.selectable_value(&mut s.fps, f, format!("{f} fps"));
            }
        });
        ui.end_row();
        ui.label(tr("Camera"));
        let cam_name = s.active_camera.and_then(|c| s.get(c)).map(|o| o.name.clone()).unwrap_or_else(|| tr("None").into());
        egui::ComboBox::from_id_salt("cam").selected_text(cam_name).show_ui(ui, |ui| {
            for o in app.scene.objects.iter().filter(|o| matches!(o.kind, ObjKind::Camera(_))) {
                ui.selectable_value(&mut s.active_camera, Some(o.id), &o.name);
            }
        });
        ui.end_row();
    });
    ui.separator();
    ui.heading(tr("World"));
    egui::Grid::new("world").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
        ui.label(tr("Background"));
        ui.color_edit_button_rgb(&mut s.world.color);
        ui.end_row();
        ui.label(tr("Ambient light"));
        ui.add(egui::Slider::new(&mut s.world.ambient, 0.0..=2.0));
        ui.end_row();
        ui.label(tr("Default sun"));
        ui.checkbox(&mut s.world.default_light, "").on_hover_text(tr("Light the scene when it has no lights"));
        ui.end_row();
    });
    ui.separator();
    ui.label(tr("3D Cursor (new objects appear here)"));
    vec3_row(ui, "Location", &mut s.cursor, 0.05, " m");
    if s != app.scene {
        app.scene = s;
        app.label("Scene Settings");
    }
    crate::ui_fx::gravity_props(app, ui);
}

fn render_props(app: &mut App, ui: &mut egui::Ui) {
    let mut r = app.scene.render.clone();
    ui.heading(tr("Render"));
    ui.label(tr("Size"));
    ui.horizontal_wrapped(|ui| {
        for (n, w, h) in [("HD", 1280, 720), ("Full HD", 1920, 1080), ("4K", 3840, 2160), ("1:1", 1080, 1080), ("9:16", 1080, 1920)] {
            if ui.selectable_label(r.width == w && r.height == h, n).clicked() {
                r.width = w;
                r.height = h;
            }
        }
    });
    ui.horizontal(|ui| {
        ui.add(egui::DragValue::new(&mut r.width).range(16..=8192).suffix(" px"));
        ui.label("×");
        ui.add(egui::DragValue::new(&mut r.height).range(16..=8192).suffix(" px"));
    });
    ui.add(egui::Slider::new(&mut r.samples, 1..=4).text(tr("Smooth edges")));
    ui.checkbox(&mut r.transparent, tr("Transparent background"));
    if r != app.scene.render {
        app.scene.render = r;
        app.label("Render Settings");
    }
    crate::ui_cinema::progressive_props(app, ui);
    ui.add_space(8.0);
    let busy = app.render_job.is_some();
    if ui.add_enabled(!busy, egui::Button::new(RichText::new(format!("📷 {}", tr("Render Image"))).size(16.0))).on_hover_text("F12").clicked() {
        app.start_render(false);
    }
    if ui.add_enabled(!busy, egui::Button::new(format!("🎞 {}", tr("Render Animation…")))).on_hover_text("Ctrl+F12").clicked() {
        app.start_render(true);
    }
    ui.horizontal(|ui| {
        if ui.add_enabled(!busy, egui::Button::new("🎞 GIF")).on_hover_text(tr("Render Animation as GIF…")).clicked() {
            app.start_render_gif();
        }
        if ui.add_enabled(!busy, egui::Button::new("🎥 MP4")).on_hover_text(tr("Render Animation as MP4…")).clicked() {
            app.start_render_mp4();
        }
    });
    if ui.button(tr("Render Queue…")).on_hover_text(tr("Line up several renders and let them run one after another. The list is saved with the project.")).clicked() {
        app.rq.open = true;
    }
    ui.label(RichText::new(tr("Animations are saved as numbered PNG images (frame_0001.png…).")).weak());
    ui.label(RichText::new(tr("GIF loops without sound; MP4 needs ffmpeg installed.")).weak());
    crate::ui_look::look_props(app, ui);
}

// ------------------------------------------------------------------ timeline

fn timeline(app: &mut App, ui: &mut egui::Ui) {
    // The curves get their own (taller) panel size, remembered separately.
    let (id, size) = if app.graph.open { ("graph_panel", 300.0) } else if app.dope.open { ("dope_panel", 260.0) } else { ("timeline", 118.0) };
    egui::Panel::bottom(id).resizable(true).default_size(size).min_size(70.0).show(ui, |ui| {
        timeline_contents(app, ui, false);
    });
}

/// "Timeline / Curves" switch at the left of the bottom panel header.
fn bottom_tabs(app: &mut App, ui: &mut egui::Ui) {
    if ui.add(egui::Button::selectable(!app.graph.open && !app.dope.open, format!("⏱ {}", tr("Timeline")))).on_hover_text(tr("Keyframes of the scene over time")).clicked() {
        app.graph.open = false;
        app.dope.open = false;
    }
    let dope = egui::Button::selectable(app.dope.open && !app.graph.open, format!("▤ {}", tr("Dope Sheet")));
    if ui.add(dope).on_hover_text(tr("Dope Sheet: every key of every object, to select, move, scale and copy (Shift+F12)")).clicked() {
        crate::dopesheet::open(app);
    }
    let curves = egui::Button::selectable(app.graph.open, format!("〰 {}", tr("Curves")));
    if ui.add(curves).on_hover_text(tr("Graph Editor: edit the animation curves (Shift+F6)")).clicked() {
        app.graph.open = true;
        app.dope.open = false;
    }
    crate::onion::header_controls(app, ui);
    let paths = egui::Button::selectable(app.dope.paths, format!("↝ {}", tr("Motion Paths")));
    if ui.add(paths).on_hover_text(tr("Show the path the selected objects follow in the viewport")).clicked() {
        app.dope.paths = !app.dope.paths;
    }
    ui.separator();
}

fn timeline_contents(app: &mut App, ui: &mut egui::Ui, scroll: bool) {
    ui.add_space(2.0);
    let mut controls = |ui: &mut egui::Ui| {
        ui.horizontal(|ui| {
            bottom_tabs(app, ui);
            let b = |ui: &mut egui::Ui, t: &str, tip: &str| ui.button(RichText::new(t).size(15.0)).on_hover_text(tr(tip));
            if b(ui, "⏮", "Jump to Start (Shift+←)").clicked() {
                Act::JumpStart.run(app, ui.ctx());
            }
            if b(ui, "◆◀", "Previous Keyframe (↓)").clicked() {
                app.jump_key(false);
            }
            let play = if app.playing { "⏸" } else { "▶" };
            if ui.add(egui::Button::new(RichText::new(play).size(17.0)).fill(if app.playing { ACCENT } else { Color32::TRANSPARENT })).on_hover_text(tr("Play / Pause (Space)")).clicked() {
                app.playing = !app.playing;
            }
            if b(ui, "▶◆", "Next Keyframe (↑)").clicked() {
                app.jump_key(true);
            }
            if b(ui, "⏭", "Jump to End (Shift+→)").clicked() {
                Act::JumpEnd.run(app, ui.ctx());
            }
            ui.separator();
            // Record the voice over the animation (becomes one more sound).
            let rec = app.recorder.busy();
            let rec_btn = egui::Button::new(RichText::new(if rec { "■" } else { "🎙" }).size(15.0).color(if rec { Color32::WHITE } else { Color32::PLACEHOLDER }))
                .fill(if rec { Color32::from_rgb(200, 45, 45) } else { Color32::TRANSPARENT });
            let tip = if rec { tr("Stop Recording") } else { tr("Record Voice: records the microphone while the animation plays from this frame") };
            if ui.add(rec_btn).on_hover_text(tip).clicked() {
                if rec { Act::StopRecording.run(app, ui.ctx()) } else { Act::RecordVoice.run(app, ui.ctx()) }
            }
            ui.separator();
            let mut f = app.frame as i32;
            ui.label(tr("Frame"));
            if ui.add(egui::DragValue::new(&mut f).speed(0.3)).changed() {
                app.set_frame(f as f32);
            }
            ui.label(tr("Start"));
            ui.add(egui::DragValue::new(&mut app.scene.frame_start).range(-10000..=app.scene.frame_end));
            ui.label(tr("End"));
            ui.add(egui::DragValue::new(&mut app.scene.frame_end).range(app.scene.frame_start..=100000));
            playback_controls(app, ui);
            ui.separator();
            let has_sel = !app.selection.is_empty() && (app.mode == Mode::Object || app.mode == Mode::Pose);
            if ui.add_enabled(has_sel, egui::Button::new(RichText::new(format!("◆ {}", tr("Insert Keyframe"))).color(KEYED))).on_hover_text(tr("Save the position, rotation and scale of the selection on this frame (I)")).clicked() {
                app.insert_key();
            }
            if ui.add_enabled(has_sel, egui::Button::new(format!("◇ {}", tr("Delete")))).on_hover_text(tr("Delete the keyframe on this frame (Alt+I)")).clicked() {
                app.delete_key();
            }
            let akc = if app.auto_key { Color32::from_rgb(230, 60, 60) } else { Color32::GRAY };
            let ak = ui.toggle_value(&mut app.auto_key, RichText::new("⏺").color(akc));
            ak.on_hover_text(tr("Auto Keying: every move adds a keyframe"));
            egui::ComboBox::from_id_salt("interp").selected_text(tr(app.interp.name())).show_ui(ui, |ui| {
                for i in Interp::ALL {
                    ui.selectable_value(&mut app.interp, i, tr(i.name()));
                }
            })
            .response
            .on_hover_text(tr("How new keyframes blend into the next one"));
            ui.separator();
            let n = app.scene.sounds.len();
            let snd = if n == 0 { "♪".to_string() } else { format!("♪ {n}") };
            if ui.button(RichText::new(snd).size(15.0)).on_hover_text(tr("Sounds…")).clicked() {
                app.ui_state.sounds_open = true;
            }
            crate::dopesheet::marker_menu(app, ui);
        });
    };
    // Scrolls sideways when the window is too narrow for every control.
    egui::ScrollArea::horizontal().id_salt("timeline_header").show(ui, &mut controls);
    if app.graph.open {
        let compact = scroll || ui.available_width() < 700.0;
        crate::graph_editor::show(app, ui, compact);
    } else if app.dope.open {
        crate::dopesheet::show(app, ui, scroll || ui.available_width() < 700.0);
    } else {
        track_area(app, ui, scroll);
    }
}

/// Preview range and playback speed, in the timeline header.
fn playback_controls(app: &mut App, ui: &mut egui::Ui) {
    let on = app.scene.preview_range.is_some();
    let b = egui::Button::selectable(on, format!("⟲ {}", tr("Preview Range")));
    if ui.add(b).on_hover_text(tr("Play and loop only a part of the animation (set its first and last frame here)")).clicked() {
        Act::TogglePreviewRange.run(app, ui.ctx());
    }
    if let Some([a, b]) = app.scene.preview_range.as_mut() {
        ui.add(egui::DragValue::new(a).range(-10000..=100000).prefix(format!("{} ", tr("Start"))));
        ui.add(egui::DragValue::new(b).range(-10000..=100000).prefix(format!("{} ", tr("End"))));
    }
    let cur = app.scene.play_speed;
    let name = |v: f32| format!("×{v}");
    egui::ComboBox::from_id_salt("play_speed").selected_text(name(cur)).width(60.0).show_ui(ui, |ui| {
        for v in atlas_core::timeline::SPEEDS {
            if ui.selectable_label((cur - v).abs() < 1e-3, name(v)).clicked() {
                app.scene.play_speed = v;
            }
        }
    })
    .response
    .on_hover_text(tr("Playback speed (1 = the scene frame rate)"));
}

fn track_area(app: &mut App, ui: &mut egui::Ui, compact: bool) {
    // Rows: summary + each selected object.
    let rows: Vec<(String, Vec<f32>, Option<ObjId>)> = {
        let mut v = vec![(tr("Summary").to_string(), app.key_frames(), None)];
        for id in app.selection.iter().take(6) {
            if let Some(o) = app.scene.get(*id) {
                if !o.action.is_empty() {
                    v.push((o.name.clone(), o.action.key_frames(), Some(*id)));
                }
            }
        }
        v
    };
    let row_h = 16.0;
    // A bottom panel shrink-wraps its content, so the track asks for the
    // room its rows need (key rows + one row per sound).
    let avail = ui.available_rect_before_wrap();
    let need = 28.0 + 18.0 + (rows.len() + app.scene.sounds.len()) as f32 * row_h;
    let h = if compact { avail.height() - 8.0 } else { need.max(avail.height() - 8.0).min(280.0) };
    if h < 20.0 {
        return;
    }
    let rect = egui::Rect::from_min_size(avail.min + egui::vec2(4.0, 2.0), egui::vec2((avail.width() - 8.0).max(20.0), (h - 4.0).max(8.0)));
    let resp = ui.allocate_rect(rect, egui::Sense::click_and_drag());
    crate::dopesheet::mark_timeline_hover(app, ui.ctx(), resp.hovered() || resp.dragged());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, ui.visuals().extreme_bg_color);
    let (s, e) = (app.scene.frame_start as f32, app.scene.frame_end.max(app.scene.frame_start + 1) as f32);
    let x_of = |f: f32| rect.min.x + 8.0 + (f - s) / (e - s) * (rect.width() - 16.0);
    let f_of = |x: f32| s + (x - rect.min.x - 8.0) / (rect.width() - 16.0) * (e - s);
    if let Some([a, b]) = app.scene.preview_range {
        let (xa, xb) = (x_of(a.min(b) as f32).clamp(rect.min.x, rect.max.x), x_of(a.max(b) as f32).clamp(rect.min.x, rect.max.x));
        painter.rect_filled(egui::Rect::from_min_max(egui::pos2(xa, rect.min.y), egui::pos2(xb, rect.min.y + 14.0)), 0.0, Color32::from_rgba_unmultiplied(230, 140, 50, 90));
    }
    let strip = egui::Rect::from_min_max(egui::pos2(rect.min.x, rect.max.y - 18.0), rect.max);
    let marker_busy = crate::dopesheet::marker_strip(app, &painter, &resp, strip, &x_of, &f_of);
    // Ruler.
    let span = e - s;
    let step = [1, 2, 5, 10, 20, 50, 100, 200, 500, 1000].into_iter().find(|st| span / *st as f32 * 40.0 < rect.width()).unwrap_or(1000);
    let mut f = (s as i32 / step) * step;
    while f as f32 <= e {
        if f as f32 >= s {
            let x = x_of(f as f32);
            painter.line_segment([egui::pos2(x, rect.min.y + 14.0), egui::pos2(x, rect.max.y)], egui::Stroke::new(1.0, Color32::from_white_alpha(14)));
            painter.text(egui::pos2(x, rect.min.y + 1.0), egui::Align2::CENTER_TOP, f.to_string(), egui::FontId::proportional(10.0), Color32::GRAY);
        }
        f += step;
    }
    let mouse = ui.ctx().pointer_latest_pos();
    let mut hovered_key: Option<(f32, Option<ObjId>)> = None;
    for (ri, (name, keys, id)) in rows.iter().enumerate() {
        let y = rect.min.y + 24.0 + ri as f32 * row_h;
        if y > rect.max.y - 22.0 {
            break;
        }
        painter.text(egui::pos2(rect.max.x - 6.0, y), egui::Align2::RIGHT_CENTER, name, egui::FontId::proportional(10.0), Color32::from_gray(120));
        for &k in keys {
            let shown = app.drag_key.filter(|(from, _)| (from - k).abs() < 0.5 && id.is_none()).map(|(_, to)| to).unwrap_or(k);
            let p = egui::pos2(x_of(shown), y);
            let hot = mouse.is_some_and(|m| m.distance(p) < 7.0);
            if hot {
                hovered_key = Some((k, *id));
            }
            let on = (k - app.frame).abs() < 0.5;
            let col = if hot { Color32::WHITE } else if on { KEYED } else { Color32::from_rgb(200, 170, 60) };
            let r = 5.0;
            painter.add(egui::Shape::convex_polygon(
                vec![p + egui::vec2(0.0, -r), p + egui::vec2(r, 0.0), p + egui::vec2(0.0, r), p + egui::vec2(-r, 0.0)],
                col,
                egui::Stroke::new(1.0, Color32::BLACK),
            ));
        }
    }
    // Sound bars: one row per timeline sound (Unity's audio bars).
    let snd_col = Color32::from_rgb(90, 180, 120);
    for (si, clip) in app.scene.sounds.iter().enumerate() {
        let y = rect.min.y + 24.0 + (rows.len() + si) as f32 * row_h;
        if y > rect.max.y - 4.0 {
            break;
        }
        let x0 = x_of(clip.start as f32).clamp(rect.min.x + 8.0, rect.max.x - 8.0);
        let (x1, known) = match app.audio.duration(clip) {
            Some(d) => (x_of(clip.end_frame(app.scene.fps, d) as f32).clamp(rect.min.x + 8.0, rect.max.x - 8.0), true),
            None => (rect.max.x - 8.0, false),
        };
        let bar = egui::Rect::from_min_max(egui::pos2(x0, y - 6.0), egui::pos2(x1.max(x0 + 4.0), y + 6.0));
        painter.rect_filled(bar, 3.0, if known { snd_col.gamma_multiply(0.55) } else { snd_col.gamma_multiply(0.25) });
        painter.rect_stroke(bar, 3.0, egui::Stroke::new(1.0, snd_col), egui::StrokeKind::Outside);
        painter.text(
            egui::pos2((x0 + 5.0).min(rect.max.x - 40.0), y),
            egui::Align2::LEFT_CENTER,
            format!("♪ {}", clip.short_name()),
            egui::FontId::proportional(10.0),
            Color32::WHITE,
        );
    }
    // Playhead.
    let px = x_of(app.frame);
    painter.line_segment([egui::pos2(px, rect.min.y), egui::pos2(px, rect.max.y)], egui::Stroke::new(2.0, Color32::from_rgb(80, 140, 230)));
    painter.rect_filled(egui::Rect::from_center_size(egui::pos2(px, rect.min.y + 7.0), egui::vec2(30.0, 14.0)), 3.0, Color32::from_rgb(80, 140, 230));
    painter.text(egui::pos2(px, rect.min.y + 7.0), egui::Align2::CENTER_CENTER, (app.frame as i32).to_string(), egui::FontId::proportional(10.0), Color32::WHITE);

    // Interaction: drag a summary key to move it, otherwise scrub.
    if resp.drag_started() && !marker_busy {
        if let Some((k, None)) = hovered_key {
            app.drag_key = Some((k, k));
        }
    }
    if let Some(m) = mouse {
        if let Some((from, _)) = app.drag_key {
            if resp.dragged() {
                app.drag_key = Some((from, f_of(m.x).round()));
            } else {
                let to = f_of(m.x).round();
                app.drag_key = None;
                if (to - from).abs() >= 0.5 {
                    let ids: Vec<ObjId> = if app.selection.is_empty() { app.scene.objects.iter().map(|o| o.id).collect() } else { app.selection.clone() };
                    for id in ids {
                        if let Some(o) = app.scene.get_mut(id) {
                            o.action.move_frame(from, to);
                        }
                    }
                    app.label("Move Keyframe");
                    app.set_frame(to);
                }
            }
        } else if (resp.dragged() || resp.clicked()) && !marker_busy {
            app.set_frame(f_of(m.x).round().clamp(s, e));
        }
    }
    if resp.secondary_clicked() {
        if let Some((k, _)) = hovered_key {
            app.set_frame(k);
            app.delete_key();
        }
    }
    resp.on_hover_text(tr("Click or drag to change frame · drag a ◆ to move it · right-click a ◆ to delete it · M adds a marker"));
}

// ------------------------------------------------------------------ status

fn status_bar(app: &mut App, ui: &mut egui::Ui) {
    egui::Panel::bottom("status").exact_size(24.0).show(ui, |ui| {
        ui.horizontal_centered(|ui| {
            let hint = if app.xform.is_some() {
                tr("Move the mouse · X/Y/Z lock an axis · Click to confirm · Esc to cancel")
            } else if app.mode == Mode::Pose {
                tr("☠ Click a bone · R rotate · G move · I keyframe · Alt+R clear rotation · Ctrl+Tab: back to Object Mode")
            } else if app.mode == Mode::Edit && app.active_object().is_some_and(|o| o.armature().is_some()) {
                tr("☠ Click a bone · E extrude · G/R/S move it · Tab: back to Object Mode")
            } else if app.mode == Mode::Edit {
                tr("🖱 Click: select vertex/face · Shift: add · G/R/S: move/rotate/scale · E: extrude · Tab: back to Object Mode")
            } else if app.mode == Mode::Paint {
                tr("🖱 Drag: paint · Ctrl+click: set the clone source · Alt+drag / middle drag: orbit · P / Shift+P: back to Object Mode")
            } else if app.mode == Mode::Sculpt {
                tr("🖱 Drag: sculpt · Shift+drag: invert the brush · Alt+drag / middle drag: orbit · V: back to Object Mode")
            } else {
                tr("🖱 Click: select · Drag empty space: box select · Middle drag / Alt+drag: orbit · Wheel: zoom · Shift+A: add · F3: search")
            };
            let mut stop = false;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (v, f, t) = app.scene.stats();
                ui.label(RichText::new(format!("v{} · {} {} · {} {} · {} {} · {} {}", crate::app::VERSION, app.scene.objects.len(), tr("objects"), v, tr("verts"), f, tr("faces"), t, tr("tris"))).weak().size(12.0));
                if app.is_dirty() {
                    ui.label(RichText::new(format!("● {}", tr("unsaved"))).color(Color32::from_rgb(230, 170, 60)).size(12.0));
                }
                if let Some(job) = &app.render_job {
                    ui.spinner();
                    let txt = if job.encoding.is_some() {
                        tr("Joining the video and the sound…").to_string()
                    } else if let Some(p) = app.rq.pass_text() {
                        p
                    } else if job.anim {
                        format!("{} {} / {}", tr("Rendering frame"), job.frame, app.scene.frame_end)
                    } else {
                        tr("Rendering…").into()
                    };
                    ui.label(txt);
                    if job.encoding.is_none() && ui.small_button(format!("■ {}", tr("Stop"))).on_hover_text(tr("Stop the render (a progressive image keeps what is ready)")).clicked() {
                        stop = true;
                    }
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(hint).weak().size(12.0)).truncate());
                });
            });
            if stop {
                app.stop_render();
            }
        });
    });
}

// ------------------------------------------------------------------ windows

fn windows(app: &mut App, ctx: &egui::Context) {
    crate::render_queue::window(app, ctx);
    crate::ui_look::windows(app, ctx);
    crate::mesh_tools::windows(app, ctx);
    if app.delete_menu {
        let mut open = true;
        egui::Window::new(tr("Delete or dissolve")).open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
            for action in [Act::Delete, Act::Dissolve] {
                if act_button(ui, app, action, false) {
                    app.delete_menu = false;
                }
            }
        });
        app.delete_menu &= open;
    }
    // Toasts (bottom-center, above the timeline).
    if !app.toasts.is_empty() {
        egui::Area::new(egui::Id::unique("toasts")).anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -150.0)).interactable(false).show(ctx, |ui| {
            for (t, _) in &app.toasts {
                egui::Frame::popup(ui.style()).fill(Color32::from_black_alpha(220)).show(ui, |ui| {
                    ui.label(RichText::new(t).color(Color32::WHITE));
                });
            }
        });
    }

    if let Some(at) = app.ui_state.add_menu_at {
        let mut close = false;
        let area = egui::Area::new(egui::Id::unique("addmenu")).order(egui::Order::Foreground).fixed_pos(at).show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_min_width(180.0);
                ui.label(RichText::new(format!("➕ {}", tr("Add"))).strong());
                ui.separator();
                let before = app.scene.objects.len();
                let mesh_before = app.edit_sel.clone();
                add_menu_items(ui, app);
                if app.scene.objects.len() != before || app.edit_sel != mesh_before {
                    close = true;
                }
            });
        });
        if close || ctx.input(|i| i.key_pressed(egui::Key::Escape)) || ctx.input(|i| i.pointer.any_pressed()) && !area.response.contains_pointer() && !egui::Popup::is_any_open(ctx) {
            app.ui_state.add_menu_at = None;
        }
    }

    palette(app, ctx);
    crate::ui_outliner::col_pick_window(app, ctx);
    crate::ux::favorites_popup(app, ctx);
    crate::ux::history_window(app, ctx);
    crate::ux::pie_window(app, ctx);
    crate::ui_script::window(app, ctx);
    crate::ui_uv::uv_window(app, ctx);
    crate::ui_world::geometry_window(app, ctx);
    crate::ui_material::window(app, ctx);
    crate::ui_nodes::window(app, ctx);
    crate::ui_select::window(app, ctx);
    crate::stability::windows(app, ctx);



    if app.ui_state.export_for.is_some() {
        export_options_window(app, ctx);
    }

    if app.ui_state.prefs_open {
        let mut open = true;
        let max_h = (ctx.content_rect().height() - 60.0).max(120.0);
        egui::Window::new(format!("⚙ {}", tr("Preferences")))
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .show(ctx, |ui| egui::ScrollArea::vertical().max_height(max_h).auto_shrink([true, true]).show(ui, |ui| prefs_ui(app, ui)));
        app.ui_state.prefs_open = open;
    }

    if app.ui_state.help_open {
        let mut open = true;
        egui::Window::new(format!("⌨ {}", tr("Keyboard Shortcuts"))).open(&mut open).default_size([420.0, 520.0]).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("🔍");
                ui.text_edit_singleline(&mut app.ui_state.help_filter);
            });
            ui.separator();
            let filter = app.ui_state.help_filter.to_lowercase();
            egui::ScrollArea::vertical().show(ui, |ui| {
                egui::Grid::new("keys").striped(true).num_columns(2).show(ui, |ui| {
                    for a in Act::all() {
                        let sc = a.shortcut_text();
                        let label = tr(a.label());
                        if sc.is_empty() || !(label.to_lowercase().contains(&filter) || a.label().to_lowercase().contains(&filter)) {
                            continue;
                        }
                        ui.label(RichText::new(sc).monospace().strong());
                        ui.label(format!("{} {label}", a.icon()));
                        ui.end_row();
                    }
                    for (k, d) in [
                        ("Middle drag", "Orbit the view"),
                        ("Shift + Middle drag", "Pan the view"),
                        ("Alt + Left drag", "Orbit (no middle button)"),
                        ("Right drag", "Pan the view"),
                        ("Wheel / pinch", "Zoom"),
                        ("Double-click", "Edit the object under the mouse"),
                        ("Ctrl (while moving)", "Snap to steps"),
                    ] {
                        ui.label(RichText::new(tr(k)).monospace().strong());
                        ui.label(tr(d));
                        ui.end_row();
                    }
                });
            });
        });
        app.ui_state.help_open = open;
    }

    glb_export_window(app, ctx);

    if app.ui_state.about_open {
        let mut open = true;
        egui::Window::new(tr("About ATLAS 3D")).open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
            ui.heading(RichText::new("ATLAS 3D").color(ACCENT));
            ui.label(format!("{} {}", tr("Version"), crate::app::VERSION));
            ui.label(tr("Lightweight 3D modeling and animation, written in Rust."));
            ui.label(tr("Inspired by Blender's workflow. Not affiliated with the Blender Foundation."));
        });
        app.ui_state.about_open = open;
    }

    if app.ui_state.render_view {
        let mut open = true;
        egui::Window::new(format!("📷 {}", tr("Render Result"))).open(&mut open).default_size([720.0, 460.0]).show(ctx, |ui| {
            ui.horizontal(|ui| {
                if ui.button(format!("💾 {}", tr("Save Image…"))).clicked() {
                    app.save_render();
                }
                if ui.button(format!("⟳ {}", tr("Render Again"))).clicked() {
                    app.start_render(false);
                }
                if let Some((w, h, _)) = &app.render_image {
                    ui.label(RichText::new(format!("{w} × {h}")).weak());
                }
            });
            if let Some(tex) = &app.render_tex {
                let avail = ui.available_size();
                let s = tex.size_vec2();
                let k = (avail.x / s.x).min(avail.y / s.y).min(1.0);
                ui.image((tex.id(), s * k));
            }
        });
        app.ui_state.render_view = open;
    }

    crate::ui_bake::window(app, ctx);
    if app.ui_state.sounds_open {
        sounds_window(app, ctx);
    }
    crate::record::banner(app, ctx);

    if let Some(c) = &app.ui_state.confirm {
        let overwrite = matches!(c, Confirm::UvTemplate(_));
        let what = match c {
            Confirm::Quit => tr("Quit"),
            Confirm::New => tr("New Scene"),
            _ => tr("Open"),
        };
        let mut choice = None;
        egui::Modal::new(egui::Id::unique("confirm")).show(ctx, |ui| {
            ui.set_width(340.0);
            ui.heading(if overwrite { tr("Replace existing UV template?") } else { tr("Unsaved changes") });
            if !overwrite { ui.label(tr("Do you want to save your changes first?")); }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if !overwrite && ui.button(RichText::new(format!("💾 {}", tr("Save"))).strong()).clicked() {
                    choice = Some(1);
                }
                if ui.button(if overwrite { tr("Replace").to_string() } else { format!("{} {what}", tr("Don't save,")) }).clicked() {
                    choice = Some(2);
                }
                if ui.button(tr("Cancel")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    choice = Some(0);
                }
            });
        });
        if let Some(ch) = choice {
            let c = app.ui_state.confirm.take().unwrap();
            if ch == 1 {
                app.save(false);
                if app.is_dirty() {
                    return; // save cancelled
                }
            }
            if ch >= 1 {
                if !overwrite { app.saved_marker(); }
                match c {
                    Confirm::UvTemplate(p) => crate::ui_uv::save_template(app, p),
                    Confirm::New => app.new_scene(),
                    Confirm::Open => app.open_dialog(),
                    Confirm::OpenPath(p) => app.load_path(p),
                    Confirm::Project(name) => app.open_project(&name),
                    Confirm::Quit => {
                        app.ui_state.allow_close = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
            }
        }
    }
}

fn sounds_window(app: &mut App, ctx: &egui::Context) {
    let mut open = true;
    let mut remove = None;
    let mut changed = false;
    egui::Window::new(format!("♪ {}", tr("Sounds"))).open(&mut open).default_size([460.0, 300.0]).show(ctx, |ui| {
        ui.horizontal(|ui| {
            act_button(ui, app, Act::AddSound, false);
            if app.recorder.busy() {
                act_button(ui, app, Act::StopRecording, false);
            } else {
                act_button(ui, app, Act::RecordVoice, false);
            }
        });
        ui.separator();
        if app.scene.sounds.is_empty() {
            ui.label(RichText::new(tr("No sounds yet: add one to hear it with the animation.")).weak());
        }
        let cur = app.frame.round() as i32;
        for (i, clip) in app.scene.sounds.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("♪ {}", clip.short_name())).strong());
                if let Some(d) = app.audio.duration(clip) {
                    ui.label(RichText::new(format!("{d:.1} s")).weak());
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(format!("🗑 {}", tr("Remove"))).clicked() {
                        remove = Some(i);
                    }
                });
            });
            ui.label(RichText::new(clip.file.clone()).weak().size(11.0));
            ui.horizontal(|ui| {
                ui.label(tr("Start frame"));
                if ui.add(egui::DragValue::new(&mut clip.start)).changed() {
                    changed = true;
                }
                if ui.button(tr("Use current frame")).on_hover_text(format!("{} ({cur})", tr("Start the sound on this frame"))).clicked() {
                    clip.start = cur;
                    changed = true;
                }
            });
            if ui.add(egui::Slider::new(&mut clip.volume, 0.0..=1.0).text(tr("Volume"))).changed() {
                clip.volume = clip.volume.clamp(0.0, 1.0);
                changed = true;
            }
            ui.separator();
        }
        ui.label(RichText::new(tr("Sounds play while the animation plays.")).weak());
        if !app.audio.has_device() {
            ui.label(RichText::new(tr("No audio device: sounds stay silent.")).weak());
        }
    });
    if changed {
        app.label("Edit Sound");
    }
    if let Some(i) = remove {
        app.remove_sound(i);
    }
    app.ui_state.sounds_open = open;
}

fn prefs_ui(app: &mut App, ui: &mut egui::Ui) {
    let rect = ui.ctx().content_rect();
    let max_h = (rect.height() - 110.0).max(120.0);
    ui.set_min_width(440.0f32.min(rect.width() - 60.0));
    match crate::ux::prefs_tabs(app, ui) {
        0 => {
            egui::ScrollArea::vertical().max_height(max_h).auto_shrink([true, true]).show(ui, |ui| prefs_grid(app, ui));
        }
        1 => crate::ux::favorites_editor(app, ui, max_h),
        _ => crate::ux::shortcuts_editor(app, ui, max_h),
    }
    crate::theme::apply(ui.ctx(), &app.prefs);
}

fn prefs_grid(app: &mut App, ui: &mut egui::Ui) {
    egui::Grid::new("prefs").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
        ui.label(tr("Language"));
        ui.horizontal(|ui| {
            for l in Lang::ALL {
                if ui.selectable_label(app.prefs.lang == l, l.native_name()).clicked() {
                    app.prefs.lang = l;
                    atlas_core::i18n::set_lang(l);
                }
            }
        });
        ui.end_row();
        ui.label(tr("Interface size"));
        let mut s = app.prefs.ui_scale;
        if ui.add(egui::Slider::new(&mut s, 0.7..=2.0).step_by(0.05)).changed() {
            app.prefs.ui_scale = s;
        }
        ui.end_row();
        if app.prefs.touch || cfg!(target_os = "android") {
            ui.label(tr("Touch button size"));
            ui.add(egui::Slider::new(&mut app.prefs.touch_button_size, 40.0..=64.0).suffix(" pt"));
            ui.end_row();
        }
        ui.label(tr("Theme"));
        ui.horizontal(|ui| {
            ui.selectable_value(&mut app.prefs.dark, true, format!("☾ {}", tr("Dark")));
            ui.selectable_value(&mut app.prefs.dark, false, format!("☀ {}", tr("Light")));
        });
        ui.end_row();
        ui.label(tr("Touch mode"));
        ui.checkbox(&mut app.prefs.touch, tr("Bigger handles, one-finger drag orbits"));
        ui.end_row();
        ui.label(tr("Button names in toolbar"));
        ui.checkbox(&mut app.prefs.toolbar_labels, "");
        ui.end_row();
        ui.label(tr("Undo steps"));
        if ui.add(egui::Slider::new(&mut app.prefs.undo_steps, 8..=256)).changed() {
            app.history.set_limit(app.prefs.undo_steps);
        }
        ui.end_row();
        ui.label(tr("Auto-save every"));
        ui.add(egui::Slider::new(&mut app.prefs.autosave_min, 0..=30).suffix(" min")).on_hover_text(tr("0 turns auto-save off"));
        ui.end_row();
    });
    crate::stability::prefs_ui(app, ui);
    crate::ui_script::prefs_section(app, ui);
    crate::theme::apply(ui.ctx(), &app.prefs);
}

fn palette(app: &mut App, ctx: &egui::Context) {
    let Some(mut q) = app.ui_state.palette.take() else { return };
    let mut run = None;
    let mut run_addon = None;
    let mut keep = true;
    let search_id = egui::Id::unique("command_search_input");
    if std::mem::take(&mut app.ui_state.palette_focus_pending) {
        ctx.memory_mut(|memory| memory.request_focus(search_id));
    }
    let available = ctx.content_rect();
    let margin = 8.0;
    let width = (available.width() - 2.0 * margin).clamp(80.0, 440.0);
    let height = (available.height() - 2.0 * margin).clamp(60.0, 380.0);
    egui::Window::new("palette")
        .title_bar(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, margin))
        .fixed_size([width, height])
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("🔍").size(18.0));
                let r = ui.add(egui::TextEdit::singleline(&mut q).id(search_id).hint_text(tr("Type to search any command…")).desired_width(f32::INFINITY));
                if r.changed() {
                    app.ui_state.palette_sel = 0;
                }
            });
            if ui.button(tr("Close")).clicked() {
                keep = false;
            }
            ui.separator();
            let ql = q.to_lowercase();
            let list: Vec<Act> = Act::all()
                .into_iter()
                .filter(|a| ql.is_empty() || tr(a.label()).to_lowercase().contains(&ql) || a.label().to_lowercase().contains(&ql))
                .collect();
            // Enabled add-ons show up here too, after the built-in commands.
            let addon_hits: Vec<usize> = crate::ui_script::enabled_addons(app)
                .into_iter()
                .filter(|i| {
                    let a = &app.script.addons[*i];
                    ql.is_empty() || a.name.to_lowercase().contains(&ql) || a.description.to_lowercase().contains(&ql)
                })
                .collect();
            let (down, up, enter, esc) = ui.input(|i| (i.key_pressed(egui::Key::ArrowDown), i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
            let n = list.len() + addon_hits.len();
            if down && n > 0 {
                app.ui_state.palette_sel = (app.ui_state.palette_sel + 1) % n;
            }
            if up && n > 0 {
                app.ui_state.palette_sel = (app.ui_state.palette_sel + n - 1) % n;
            }
            if esc {
                keep = false;
            }
            egui::ScrollArea::vertical().show(ui, |ui| {
                for (i, a) in list.iter().enumerate() {
                    let en = a.enabled(app);
                    let sel = i == app.ui_state.palette_sel;
                    let star = if app.prefs.favorites.contains(&a.id()) { "★" } else { " " };
                    let r = ui.add_enabled(en, egui::Button::selectable(sel, format!("{star} {}  {}", a.icon(), tr(a.label()))).shortcut_text(a.shortcut_text()));
                    r.context_menu(|ui| crate::ux::favorite_menu(ui, app, *a));
                    if sel {
                        r.scroll_to_me(None);
                    }
                    if r.clicked() || (sel && enter && en) {
                        run = Some(*a);
                    }
                }
                for (k, i) in addon_hits.iter().enumerate() {
                    let sel = list.len() + k == app.ui_state.palette_sel;
                    let a = &app.script.addons[*i];
                    let r = ui.add(egui::Button::selectable(sel, format!("⚙  {}", a.name)));
                    let r = if a.description.is_empty() { r } else { r.on_hover_text(a.description.clone()) };
                    if sel {
                        r.scroll_to_me(None);
                    }
                    if r.clicked() || (sel && enter) {
                        run_addon = Some(*i);
                    }
                }
                if list.is_empty() && addon_hits.is_empty() {
                    ui.label(RichText::new(tr("Nothing found")).weak());
                }
            });
        });
    if run.is_some() || run_addon.is_some() || !keep {
        ctx.memory_mut(|memory| memory.surrender_focus(search_id));
    }
    if let Some(i) = run_addon {
        crate::ui_script::run_addon(app, i);
        keep = false;
    }
    if let Some(a) = run {
        a.run(app, ctx);
        keep = false;
    }
    if keep && app.ui_state.palette.is_none() {
        app.ui_state.palette = Some(q);
    }
}

/// Options shown before exporting FBX / USD: what to include, scale and up axis.
fn export_options_window(app: &mut App, ctx: &egui::Context) {
    use atlas_core::io::scene_export::UpAxis;
    let Some(ext) = app.ui_state.export_for else { return };
    let mut open = true;
    let mut go = false;
    let mut cancel = false;
    let h = if app.prefs.touch { app.prefs.touch_button_size } else { 30.0 };
    egui::Window::new(format!("📤 {}", tr("Export options"))).open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
        ui.spacing_mut().interact_size.y = h.min(44.0);
        let o = &mut app.ui_state.export;
        ui.checkbox(&mut o.selection_only, tr("Selection only"));
        ui.checkbox(&mut o.apply_modifiers, tr("Apply modifiers"));
        ui.checkbox(&mut o.animation, tr("Animation"));
        ui.horizontal(|ui| {
            ui.label(tr("Scale"));
            ui.add(egui::DragValue::new(&mut o.scale).speed(0.01).range(0.0001..=10000.0));
        });
        ui.horizontal(|ui| {
            ui.label(tr("Up axis"));
            ui.selectable_value(&mut o.up, UpAxis::Y, "Y");
            ui.selectable_value(&mut o.up, UpAxis::Z, "Z");
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.add_sized([120.0, h.min(44.0)], egui::Button::new(format!("📤 {}", tr("Export…")))).clicked() {
                go = true;
            }
            if ui.add_sized([90.0, h.min(44.0)], egui::Button::new(tr("Cancel"))).clicked() {
                cancel = true;
            }
        });
    });
    if go {
        app.ui_state.export_for = None;
        app.export_dialog(ext);
    } else if cancel || !open {
        app.ui_state.export_for = None;
    }
}

/// GLB export options: what to include, then the file dialog.
fn glb_export_window(app: &mut App, ctx: &egui::Context) {
    let Some(mut o) = app.ui_state.glb_dialog.take() else { return };
    let mut open = true;
    let mut go = false;
    let mut cancel = false;
    egui::Window::new(format!("📤 {}", tr("Export glTF (.glb)"))).open(&mut open).default_width(380.0).resizable(false).collapsible(false).show(ctx, |ui| {
        ui.checkbox(&mut o.selection_only, tr("Selection only"));
        ui.checkbox(&mut o.apply_modifiers, tr("Apply modifiers"));
        ui.checkbox(&mut o.animation, tr("Include animation"));
        ui.add_enabled_ui(o.animation, |ui| {
            ui.horizontal(|ui| {
                ui.label(tr("Frame range"));
                ui.add(egui::DragValue::new(&mut o.frame_start).prefix(format!("{} ", tr("Start"))));
                ui.add(egui::DragValue::new(&mut o.frame_end).prefix(format!("{} ", tr("End"))));
            });
        });
        o.frame_end = o.frame_end.max(o.frame_start);
        ui.add(egui::Label::new(RichText::new(tr("Cameras, lights and parents are kept. Animation is sampled once per frame.")).weak().small()).wrap());
        ui.separator();
        ui.horizontal(|ui| {
            go = ui.button(format!("📤 {}", tr("Export"))).clicked();
            cancel = ui.button(tr("Cancel")).clicked();
        });
    });
    if go {
        app.ui_state.glb_opts = Some(o);
        app.export_dialog("glb");
    } else if open && !cancel {
        app.ui_state.glb_dialog = Some(o);
    }
}
